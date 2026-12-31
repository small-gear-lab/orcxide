//! The offer under the toolbar of a sign-in page to import that site's login from another browser of this computer.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/renderer/src/components/browser-pane/assemble-chrome/feedback/BrowserSignInImportBanner.tsx`,
//! `BrowserPageSignInImportBanner.tsx` and `src/main/browser/cookies/sign-in-import/browser-sign-in-import-offers.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Run, now, refusal};
use crate::browser::import::sign_in::{self, Source};
use crate::browser::{driven_at, session};
use crate::i18n::{tr, trf};
use crate::workbench::dialog::button;
use crate::workbench::{Overlay, Workbench};

/// How long a page is left to settle before it is looked at.
const SETTLE: Duration = Duration::from_millis(300);
/// Single-page sign-in forms often render after the load.
const LATE_FORM: Duration = Duration::from_millis(1500);
/// Under this an import reads as instant; past it the button shows it's working.
const SPINNER: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Offered,
    Importing { shown: bool },
    Failed { reason: String, open: bool },
}

/// What is offered on the page that is shown.
#[derive(Debug, Clone)]
pub(super) struct Offer {
    profile: String,
    site: String,
    source: Source,
    phase: Phase,
}

/// The name of a browser as it reads in a short line.
fn short(label: &str) -> &str {
    match label {
        "Google Chrome" => "Chrome",
        "Microsoft Edge" => "Edge",
        other => other,
    }
}

/// A failure in a line, and all of it when that is long or names files.
fn summarized(reason: &str, fallback: &str) -> (String, Option<String>) {
    let reason = reason.trim();
    if reason.is_empty() {
        return (fallback.to_owned(), None);
    }
    let technical =
        |said: &str| said.contains('\n') || said.contains('/') || said.contains("SQLITE_");
    if reason.chars().count() <= 120 && !technical(reason) {
        return (reason.to_owned(), None);
    }
    let first = reason
        .find(['.', '!', '?'])
        .map(|end| &reason[..=end])
        .filter(|first| first.chars().count() <= 100 && !technical(first));
    let summary = first.unwrap_or(fallback).to_owned();
    (summary, Some(reason.to_owned()))
}

impl Workbench {
    fn suggests_sign_in_import(&self) -> bool {
        let config = self.browser_config();
        config.is_ok_and(|config| config.suggest_sign_in_import.unwrap_or(true))
    }

    /// Look at the page that is shown, once it has moved: a sign-in page may get the offer.
    pub(in crate::workbench) fn consider_sign_in(&mut self, cx: &Context<Self>) {
        let url = self.page_address().to_owned();
        if self.browser.imports.considered == url {
            return;
        }
        self.browser.imports.considered.clone_from(&url);
        self.browser.imports.looks += 1;
        let look = self.browser.imports.looks;
        // An offer is of the page it was made on. An import that is under way says what came of it.
        let importing = matches!(
            self.browser.imports.offer,
            Some(Offer {
                phase: Phase::Importing { .. },
                ..
            })
        );
        if !importing {
            self.browser.imports.offer = None;
        }
        let Some(page) = sign_in::page(&url) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let Ok(Some((profile, target, places))) =
                this.update(cx, |this, _| this.may_offer(look, &page.site))
            else {
                return;
            };
            if page.needs_field {
                let directory = target.clone();
                let program = crate::workbench::settings::browser_program();
                let probe = move || {
                    session(&directory, program.as_deref())
                        .and_then(|mut session| session.shows_sign_in_field())
                        .unwrap_or(false)
                };
                if !cx
                    .background_spawn({
                        let probe = probe.clone();
                        async move { probe() }
                    })
                    .await
                {
                    cx.background_executor().timer(LATE_FORM).await;
                    if !cx.background_spawn(async move { probe() }).await {
                        return;
                    }
                }
            }
            let site = page.site.clone();
            let found = cx.background_spawn(async move {
                let scratch = target.parent().unwrap_or(&target);
                sign_in::source(&places, &site, now(), scratch)
            });
            let Some(source) = found.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                // What was asked before may have changed while the browsers were read.
                if this.may_offer(look, &page.site).is_some()
                    && !this.browser.imports.memory.nothing_newer(
                        &profile,
                        &page.site,
                        source.newest,
                    )
                {
                    this.browser.imports.offer = Some(Offer {
                        profile,
                        site: page.site,
                        source,
                        phase: Phase::Offered,
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The profile and its directory, and where the browsers are, when the look numbered `look` may offer `site`.
    fn may_offer(
        &self,
        look: u64,
        site: &str,
    ) -> Option<(
        String,
        std::path::PathBuf,
        crate::browser::import::sources::Places,
    )> {
        let imports = &self.browser.imports;
        // Nothing is imported into the browser of an SSH host.
        if imports.looks != look
            || self.overlay != Some(Overlay::Browser)
            || self.browser_is_routed()
            || !self.suggests_sign_in_import()
        {
            return None;
        }
        let places = imports.places.clone()?;
        let profile = self.tab_profile()?.id;
        if imports.memory.answered(&profile, site) {
            return None;
        }
        let target = self.import_target(&profile).ok()?;
        // Never on a page that an agent drove since the person last touched it.
        if driven_at(&target).is_some_and(|driven| driven > imports.touched) {
            return None;
        }
        Some((profile, target, places))
    }

    /// "Not now", or "Don’t ask" with `for_good`.
    fn dismiss_offer(&mut self, for_good: bool, cx: &mut Context<Self>) {
        if let Some(offer) = self.browser.imports.offer.take() {
            self.browser
                .imports
                .memory
                .answer(&offer.profile, &offer.site, for_good);
            cx.notify();
        }
    }

    fn import_offered(&mut self, window: &Window, cx: &mut Context<Self>) {
        let target = self
            .browser
            .imports
            .offer
            .as_ref()
            .map(|offer| self.import_target(&offer.profile));
        let bus = self.browser.imports.bus.clone();
        let places = self.browser.imports.places.clone();
        let (Some(offer), Some(target)) = (&mut self.browser.imports.offer, target) else {
            return;
        };
        offer.phase = Phase::Importing { shown: false };
        let offer = offer.clone();
        let source = offer.source.clone();
        let done = cx.background_spawn(async move {
            let found = places.map_or_else(Vec::new, |places| {
                crate::browser::import::sources::detect(&places)
            });
            let (folder, name) = found
                .iter()
                .find(|browser| browser.family == source.family)
                .and_then(|browser| browser.profile(&source.directory))
                .map(|profile| (profile.folder.clone(), profile.name.clone()))
                .ok_or_else(|| {
                    refusal(
                        &crate::browser::import::chromium::Refused::NoDatabase,
                        source.label,
                        None,
                    )
                })?;
            Run {
                bus,
                family: source.family,
                label: source.label,
                directory: source.directory.clone(),
                name,
                folder,
                target,
                program: crate::workbench::settings::browser_program(),
                sites: Some(vec![offer.site]),
                files: super::files::Files::default(),
            }
            .cookies()
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SPINNER).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(offer) = &mut this.browser.imports.offer
                    && offer.phase == (Phase::Importing { shown: false })
                {
                    offer.phase = Phase::Importing { shown: true };
                    cx.notify();
                }
            });
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.offer_done(done, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn offer_done(
        &mut self,
        done: Result<super::Cookies, String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut offer) = self.browser.imports.offer.take() else {
            return;
        };
        let failure = match &done {
            Ok(cookies) if cookies.imported == 0 => cookies.warning(),
            Ok(_) => None,
            Err(reason) => Some(reason.clone()),
        };
        if let Some(reason) = failure {
            offer.phase = Phase::Failed {
                reason,
                open: false,
            };
            self.browser.imports.offer = Some(offer);
            return cx.notify();
        }
        let Ok(cookies) = done else {
            return;
        };
        let imports = &mut self.browser.imports;
        imports
            .memory
            .imported(&offer.profile, &cookies.sites, now());
        imports.memory.answer(&offer.profile, &offer.site, false);
        let named = format!("{} ({})", offer.source.label, offer.source.profile);
        self.note_import_source(&offer.profile, &named);
        let template = if cookies.imported == 1 {
            "Imported {} {} cookie from {}"
        } else {
            "Imported {} {} cookies from {}"
        };
        let count = cookies.imported.to_string();
        let mut said = trf(template, &[&count, &offer.site, short(offer.source.label)]);
        if let Some(warning) = cookies.warning() {
            said = format!("{said} {warning}");
        }
        self.reload_for_import(said, window, cx);
    }

    /// Why an import from the offer failed, under its title.
    fn offer_failure(offer: &Offer, browser: &str, cx: &Context<Self>) -> Option<Div> {
        let Phase::Failed { reason, open } = &offer.phase else {
            return None;
        };
        let theme = cx.theme();
        let fallback = trf("Could not import login from {}.", &[browser]);
        let (summary, details) = summarized(reason, &fallback);
        let toggle = details.is_some().then(|| {
            div()
                .id("sign-in-details")
                .cursor_pointer()
                .underline()
                .text_color(theme.muted_foreground)
                .child(if *open {
                    tr("Hide details")
                } else {
                    tr("Show details")
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(Offer {
                        phase: Phase::Failed { open, .. },
                        ..
                    }) = &mut this.browser.imports.offer
                    {
                        *open = !*open;
                        cx.notify();
                    }
                }))
        });
        let details = details
            .filter(|_| *open)
            .map(|details| div().w_full().text_color(theme.danger).child(details));
        Some(
            div()
                .debug_selector(|| "sign-in-failure".to_owned())
                .text_xs()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(div().text_color(theme.danger).child(summary))
                .children(toggle)
                .children(details),
        )
    }

    pub(in crate::workbench) fn sign_in_banner(&self, cx: &Context<Self>) -> Option<Div> {
        let offer = self.browser.imports.offer.as_ref()?;
        if !self.suggests_sign_in_import() {
            return None;
        }
        let theme = cx.theme();
        let browser = short(offer.source.label);
        let title = trf("Import {} login from {}?", &[&offer.site, browser]);
        let busy = matches!(offer.phase, Phase::Importing { .. });
        let failure = Self::offer_failure(offer, browser, cx);
        let import = match offer.phase {
            Phase::Importing { shown: true } => tr("Importing…"),
            Phase::Failed { .. } => tr("Retry"),
            _ => tr("Import"),
        };
        Some(
            div()
                .debug_selector(|| "sign-in-offer".to_owned())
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
                        .children(failure),
                )
                .child(
                    button("sign-in-never", tr("Don’t ask"), false, cx)
                        .debug_selector(|| "sign-in-never".to_owned())
                        .when(!busy, |never| {
                            never.on_click(
                                cx.listener(|this, _, _, cx| this.dismiss_offer(true, cx)),
                            )
                        }),
                )
                .child(
                    button("sign-in-import", import, true, cx)
                        .debug_selector(|| "sign-in-import".to_owned())
                        .when(!busy, |button| {
                            button.on_click(cx.listener(|this, _, window, cx| {
                                this.import_offered(window, cx);
                            }))
                        }),
                )
                .child(
                    div()
                        .id("sign-in-not-now")
                        .debug_selector(|| "sign-in-not-now".to_owned())
                        .cursor_pointer()
                        .child(Icon::new(IconName::X).small())
                        .when(!busy, |close| {
                            close.on_click(
                                cx.listener(|this, _, _, cx| this.dismiss_offer(false, cx)),
                            )
                        }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::summarized;

    #[test]
    fn a_long_or_technical_failure_is_said_short_with_the_rest_behind_it() {
        let short = "No cookies found in Chromium.";
        assert_eq!(summarized(short, "f"), (short.to_owned(), None));
        let technical = "Could not start. open /x/y: denied";
        assert_eq!(
            summarized(technical, "f"),
            ("Could not start.".to_owned(), Some(technical.to_owned()))
        );
        assert_eq!(summarized("/x: no", "f").0, "f");
    }
}
