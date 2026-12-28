// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/right-sidebar/source-control/listing/too-many-changes-banner.tsx
//   src/renderer/src/components/right-sidebar/source-control/sync/use-status-refresh.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the list of changes says when there are too many, and the offer to ignore the folder that causes it.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::Act;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

impl Workbench {
    pub(super) fn huge_banner(&self, cx: &Context<Self>) -> Option<Div> {
        let folder = self.diff.huge.clone()?;
        let offer = (!folder.is_empty()
            && !self.diff.offers_answered.contains(&self.diff.directory))
        .then(|| Self::ignore_offer(folder, cx));
        let actions = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                button("huge-stage-all", tr("Stage All"), false, cx)
                    .debug_selector(|| "huge-stage-all".to_owned())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.act(Act::StageAll, window, cx)),
                    ),
            )
            .child(
                button("huge-retry", tr("Retry"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.read_changes(window, cx))),
            );
        Some(
            div()
                .debug_selector(|| "too-many-changes".to_owned())
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().warning)
                .text_xs()
                .child(trf(
                    "Too many changes detected. Only the first {} changes are shown.",
                    &["1,000"],
                ))
                .child(actions)
                .children(offer),
        )
    }

    fn ignore_offer(folder: String, cx: &Context<Self>) -> Div {
        let question = trf(
            "This repository has too many active changes. Add “{}” to .gitignore?",
            &[&folder],
        );
        let actions = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                button("huge-dismiss", tr("Dismiss"), false, cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.diff
                            .offers_answered
                            .insert(this.diff.directory.clone());
                        cx.notify();
                    },
                )),
            )
            .child(
                button("huge-ignore", tr("Add to .gitignore"), false, cx)
                    .debug_selector(|| "huge-ignore".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ignore_huge_folder(folder.clone(), window, cx);
                    })),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(question)
            .child(actions)
    }

    fn ignore_huge_folder(&mut self, folder: String, window: &Window, cx: &Context<Self>) {
        let (directory, top) = (self.diff.directory.clone(), self.diff.top.clone());
        self.diff.offers_answered.insert(directory);
        let adding = cx.background_spawn(async move { orcxide_core::ignore_folder(&top, &folder) });
        cx.spawn_in(window, async move |this, cx| {
            let added = adding.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(error) = added {
                    this.tell(error.to_string(), cx);
                }
                this.read_changes(window, cx);
                cx.notify();
            });
        })
        .detach();
    }
}
