//! The question whether a link of the page may open another application.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/renderer/src/components/browser-pane/page-prompts/browser-external-app-prompt.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::cell::Cell;
use std::rc::Rc;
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
        // Ticked, the site is not asked about again: as Orca's, which keeps it when the link is opened.
        let always = Rc::new(Cell::new(false));
        let label = site
            .as_ref()
            .map(|site| trf("Always allow {} to open {} links", &[site, &scheme]));
        let title = trf("Open this {} link?", &[&scheme]);
        let kept = always.clone();
        let open = Choice::new("external-open", "Open link", false, move |this, _, cx| {
            if let Some(site) = &site
                && kept.get()
                && let Err(problem) = allow(&profile, site, &scheme)
            {
                this.browser.said = Some(problem.to_string().into());
            }
            cx.open_url(&url);
        });
        let ticket = self.next_id();
        let mut asked = Confirmation::new(title, vec![Line::Text(said)], vec![open], ticket, cx);
        if let Some(label) = label {
            asked = asked.with_option(label, always);
        }
        self.ask_confirmation(asked, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};

    use crate::browser::BrowserTab;
    use crate::browser::external::allowed;
    use crate::workbench::tests::workbench;

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let found = cx.debug_bounds(selector);
        let at = found.unwrap_or_else(|| panic!("no {selector}")).center();
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn a_site_is_let_through_from_then_on_only_when_that_is_ticked_and_the_link_opened(
        cx: &mut TestAppContext,
    ) {
        let profile = std::env::temp_dir().join(format!("orcxide-external-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(&profile).expect("directory");
        let (view, cx) = workbench(cx);
        let ask = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.browser.live.profile.clone_from(&profile);
                    this.browser.tabs = vec![BrowserTab {
                        id: "a".to_owned(),
                        title: String::new(),
                        url: "http://localhost:1/".to_owned(),
                        opener: None,
                    }];
                    "a".clone_into(&mut this.browser.shown);
                    this.ask_external_app("zoommtg://join".to_owned(), window, cx);
                });
            });
            cx.run_until_parked();
        };
        let let_through = || allowed(&profile, "http://localhost:1", "zoommtg");
        ask(cx);
        click(cx, "external-open");
        assert!(!let_through(), "once");
        ask(cx);
        click(cx, "confirmation-option");
        click(cx, "cancel");
        assert!(!let_through(), "given up");
        ask(cx);
        click(cx, "confirmation-option");
        click(cx, "external-open");
        assert!(let_through());
        let _ = std::fs::remove_dir_all(&profile);
    }
}
