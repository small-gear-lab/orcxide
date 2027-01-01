//! The answers about what sites may use, in the settings of the browser.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6, what is shown and said:
//! `src/renderer/src/components/settings/browser/BrowserSitePermissionsSetting.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use crate::browser::profiles;
use crate::browser::site_permissions::{self, EXTERNAL_APP, PERMISSIONS};
use crate::i18n::{tr, trf};
use crate::workbench::dialog::button;

const TITLE: &str = "Site permissions";
const SAID: &str =
    "Review site permissions for your camera, microphone, location, external apps and more.";

impl Workbench {
    pub(super) fn site_permissions_sought(sought: &str) -> bool {
        let words = [
            TITLE,
            SAID,
            "permissions",
            "camera",
            "microphone",
            "location",
        ];
        let found = |said: &str| said.to_lowercase().contains(sought);
        words.iter().any(|word| found(tr(word)))
            || ["notifications", "clipboard", "apps"]
                .iter()
                .any(|&word| found(word))
    }

    fn keep_permission(
        &mut self,
        profile: &Path,
        site: &str,
        permission: &str,
        decision: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if site_permissions::keep(profile, site, &[permission], decision).is_err() {
            self.settings.profiles.permissions_said =
                Some(tr("Couldn't change this permission. Try again.").to_owned());
        } else {
            self.settings.profiles.permissions_said = None;
        }
        cx.notify();
    }

    /// What was answered for one site, each answer to be changed.
    fn site_permission_rows(
        named: &str,
        (directory, site): (&Path, &str),
        decisions: &BTreeMap<String, bool>,
        cx: &Context<Self>,
    ) -> Vec<Div> {
        // The permissions in the order they are asked in, then the applications.
        let asked = PERMISSIONS
            .iter()
            .filter(|(name, ..)| decisions.contains_key(*name))
            .map(|&(name, _, label, _)| (name.to_owned(), tr(label).to_owned(), true));
        let applications = decisions.keys().filter_map(|key| {
            let scheme = key.strip_prefix(EXTERNAL_APP)?;
            Some((key.clone(), trf("Open {} links", &[scheme]), false))
        });
        asked
            .chain(applications)
            .enumerate()
            .map(|(row, (key, label, blocks))| {
                let now = decisions.get(&key).copied();
                let choice = |answer: &'static str, label, decision: Option<bool>| {
                    let id = format!("{named}-{row}-{answer}");
                    let (directory, site, key) =
                        (directory.to_owned(), site.to_owned(), key.clone());
                    let chosen = decision.is_some() && now == decision;
                    button(SharedString::from(id.clone()), tr(label), chosen, cx)
                        .debug_selector(move || id)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.keep_permission(&directory, &site, &key, decision, cx);
                        }))
                };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(label))
                    .child(choice("allow", "Allow", Some(true)))
                    .when(blocks, |row| {
                        row.child(choice("block", "Block", Some(false)))
                    })
                    .child(choice("ask", "Ask again", None))
            })
            .collect()
    }

    pub(super) fn site_permission_card(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (root, old) = self.profile_roots_shown()?;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let all = profiles::list(&root, &old);
        let several = all.len() > 1;
        let mut cards = Vec::new();
        for (of, profile) in all.into_iter().enumerate() {
            let directory = root.join(&profile.id);
            for (at, (site, decisions)) in
                site_permissions::listed(&directory).into_iter().enumerate()
            {
                let name = match site.as_str() {
                    "file://" => tr("Local files").to_owned(),
                    site => site.strip_prefix("https://").unwrap_or(site).to_owned(),
                };
                let heading = if several {
                    format!("{name} · {}", profile.label)
                } else {
                    name
                };
                let rows = Self::site_permission_rows(
                    &format!("permission-{of}-{at}"),
                    (&directory, &site),
                    &decisions,
                    cx,
                );
                cards.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .px_3()
                        .py_2()
                        .child(div().font_weight(FontWeight::MEDIUM).child(heading))
                        .children(rows),
                );
            }
        }
        let none = cards.is_empty();
        Some(
            div()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(TITLE)))
                        .child(div().text_color(muted).child(tr(SAID))),
                )
                .when(none, |card| {
                    card.child(
                        div()
                            .text_color(muted)
                            .child(tr("No sites have been allowed or blocked yet.")),
                    )
                })
                .children(
                    self.settings
                        .profiles
                        .permissions_said
                        .clone()
                        .map(|said| div().text_color(theme.danger).child(said)),
                )
                .children(cards)
                .into_any_element(),
        )
    }
}
