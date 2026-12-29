//! The question whether a link of the page may open another application.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/renderer/src/components/browser-pane/page-prompts/browser-external-app-prompt.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::time::{Duration, Instant};

use gpui_kit::*;

use crate::browser::external::{allow, allowed, scheme_of, site_of};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};

/// A page that asks again and again is given one application for a click, as near as that can be told.
const ONE_EACH: Duration = Duration::from_secs(3);

impl Workbench {
    pub(super) fn ask_external_app(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(scheme) = scheme_of(&url) else {
            return;
        };
        let shown = &self.browser.shown;
        let page = self.browser.tabs.iter().find(|tab| tab.id == *shown);
        let site = page.and_then(|tab| site_of(&tab.url));
        let profile = self.browser.live.profile.clone();
        if let Some(site) = &site
            && allowed(&profile, site, &scheme)
        {
            let lately = |at: Instant| at.elapsed() < ONE_EACH;
            if !self.browser.launched.is_some_and(lately) {
                self.browser.launched = Some(Instant::now());
                cx.open_url(&url);
            }
            return;
        }
        // What is asked already is not asked over.
        if self.confirmation.is_some() {
            return;
        }
        let said = site.as_ref().map_or_else(
            || tr("A page in the browser wants to open another application.").to_owned(),
            |site| trf("{} wants to open another application.", &[site]),
        );
        let link = url.clone();
        let mut choices = vec![Choice::new(
            "external-open",
            "Open link",
            false,
            move |_, _, cx| cx.open_url(&link),
        )];
        if let Some(site) = site {
            let label = trf("Always allow {} to open {} links", &[&site, &scheme]);
            let scheme = scheme.clone();
            let always = Choice::new(
                "external-always",
                "Always allow",
                false,
                move |this, _, cx| {
                    if let Err(problem) = allow(&profile, &site, &scheme) {
                        this.browser.said = Some(problem.to_string().into());
                    }
                    cx.open_url(&url);
                },
            );
            choices.push(always.saying(Some(label)));
        }
        let title = trf("Open this {} link?", &[&scheme]);
        let ticket = self.next_id();
        let asked = Confirmation::new(title, vec![Line::Text(said)], choices, ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }
}
