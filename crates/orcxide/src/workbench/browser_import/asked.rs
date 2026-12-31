// The question and its wording follow Orca (https://github.com/stablyai/orca), commit 2f0351315a:
//   src/renderer/src/components/browser-pane/page-prompts/browser-cookie-import-prompt.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An agent asked on the command line for cookies of another browser: the person is asked, and only then are they
//! read and written.

use std::collections::BTreeSet;

use gpui_kit::*;

use super::refresh::{Failed, labelled};
use super::{Run, now};
use crate::browser::import::asked::{self, Answer, Request, Wanted};
use crate::browser::import::sources;
use crate::cli::cookie_answers as said;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};

/// The request that is asked about or carried out.
#[derive(Debug, Clone)]
pub(in crate::workbench) struct Pending {
    id: String,
    /// That of the question; none once it was answered.
    ticket: Option<u64>,
}

impl Workbench {
    /// Ask about the request that waits, and say so when the question went away without a yes.
    pub(in crate::workbench) fn answer_cookie_requests(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.bots.automations.clone() else {
            return;
        };
        if self.is_secondary() {
            return;
        }
        if let Some(pending) = self.browser.imports.asking.clone() {
            let Some(ticket) = pending.ticket else {
                return;
            };
            let shown = self.confirmation.as_ref().map(|c| c.ticket) == Some(ticket);
            // Given up by the command that asked.
            let gone = !asked::holds(&store, &pending.id);
            if shown && gone {
                self.confirmation = None;
                self.browser.imports.asking = None;
                cx.notify();
            } else if !shown {
                self.browser.imports.asking = None;
                if !gone {
                    let said = said::DENIED.to_owned();
                    let _ = asked::answer(&store, &pending.id, Answer { done: false, said });
                }
            }
            return;
        }
        // Another question is answered first.
        if self.confirmation.is_some() {
            return;
        }
        let Some(request) = asked::waiting(&store, now() / 1000) else {
            return;
        };
        match self.cookie_question(&request) {
            Ok((title, line, label, run)) => {
                let mut lines = vec![Line::Text(line)];
                // Name what a yes loses: a refresh otherwise keeps what changed here.
                if run.refresh == Some(true) {
                    let lost = tr(
                        "Cookies of these sites that changed in orcxide since the import are overwritten.",
                    );
                    lines.push(Line::Warning(lost.to_owned()));
                }
                let ticket = self.next_id();
                self.browser.imports.asking = Some(Pending {
                    id: request.id.clone(),
                    ticket: Some(ticket),
                });
                let allow = Choice::new("allow-cookies", label, false, move |this, _, cx| {
                    this.carry_out_cookies(&run, cx);
                });
                let question = Confirmation::new(title, lines, vec![allow], ticket, cx)
                    .cancel_named("Don't allow");
                self.ask_confirmation(question, window, cx);
            }
            Err(said) => {
                let _ = asked::answer(&store, &request.id, Answer { done: false, said });
            }
        }
    }

    /// The title, the sentence and the button of the question, and what a yes does.
    fn cookie_question(
        &self,
        request: &Request,
    ) -> Result<(String, String, &'static str, Allowed), String> {
        let profile = match &request.profile {
            Some(wanted) => {
                let (root, old) = self.profile_roots_shown().ok_or(said::NO_PROFILES)?;
                let all = crate::browser::profiles::list(&root, &old);
                let found = all
                    .into_iter()
                    .find(|p| p.id == *wanted || p.label == *wanted);
                found.ok_or_else(|| said::unknown_profile(wanted))?
            }
            None => self.used_profile().ok_or(said::NO_PROFILE)?,
        };
        let (family, directory, sites, refresh) = match &request.wanted {
            Wanted::Import {
                family,
                directory,
                sites,
            } => (family.clone(), directory.clone(), sites.clone(), None),
            Wanted::Refresh { include_changed } => {
                let held = self
                    .refresh_record(&profile.id)
                    .ok_or(said::NOTHING_IMPORTED)?;
                let sites: Vec<String> = held.sites.keys().cloned().collect();
                let source = held.source;
                (
                    source.family,
                    Some(source.directory),
                    sites,
                    Some(*include_changed),
                )
            }
        };
        let source = labelled(
            &crate::browser::import::refresh::Source {
                family: family.clone(),
                directory: directory.clone().unwrap_or_default(),
                name: directory.clone().unwrap_or_default(),
            },
            false,
        );
        let listed = sites.join(", ");
        let title = match sites.as_slice() {
            [one] => trf("An agent wants your {} sign-in", &[one]),
            _ => trf(
                "An agent wants sign-ins for {} sites",
                &[&sites.len().to_string()],
            ),
        };
        let line = match (refresh.is_some(), sites.as_slice()) {
            (true, [one]) => trf(
                "Refresh {} cookies from {} into this profile. Other sites aren't touched.",
                &[one, &source],
            ),
            (true, _) => trf(
                "Refresh cookies for {} from {} into this profile. Other sites aren't touched.",
                &[&listed, &source],
            ),
            (false, [one]) => trf(
                "Import {} cookies from {} into this profile. Other sites aren't touched.",
                &[one, &source],
            ),
            (false, _) => trf(
                "Import cookies for {} from {} into this profile. Other sites aren't touched.",
                &[&listed, &source],
            ),
        };
        let label = if refresh.is_some() {
            "Refresh"
        } else {
            "Import"
        };
        let allowed = Allowed {
            profile: profile.id,
            family,
            directory,
            sites,
            refresh,
        };
        Ok((title, line, label, allowed))
    }

    fn carry_out_cookies(&mut self, allowed: &Allowed, cx: &Context<Self>) {
        let (Some(store), Some(pending)) = (
            self.bots.automations.clone(),
            self.browser.imports.asking.as_mut(),
        ) else {
            return;
        };
        pending.ticket = None;
        let id = pending.id.clone();
        let held = match allowed.refresh {
            Some(_) => self.refresh_record(&allowed.profile),
            None => None,
        };
        let places = self.browser.imports.places.clone();
        let bus = self.browser.imports.bus.clone();
        let target = self.import_target(&allowed.profile);
        let program = crate::workbench::settings::browser_program();
        let allowed = allowed.clone();
        let imported_into = allowed.profile.clone();
        let done = cx.background_spawn(async move {
            let found = places.map_or_else(Vec::new, |places| sources::detect(&places));
            let browser = found.iter().find(|b| b.family == allowed.family);
            let source = browser.and_then(|browser| {
                let directory = allowed.directory.as_deref().unwrap_or(&browser.selected);
                Some((browser, browser.profile(directory)?))
            });
            let Some((browser, profile)) = source else {
                return Err(said::NO_SOURCE.to_owned());
            };
            let mut run = Run {
                bus,
                family: browser.family,
                label: browser.label,
                directory: profile.directory.clone(),
                name: profile.name.clone(),
                folder: profile.folder.clone(),
                target,
                program,
                sites: Some(allowed.sites.clone()),
                files: super::files::Files::default(),
            };
            if let (Some(include_changed), Some(held)) = (allowed.refresh, held) {
                run.sites = None;
                return match run.refresh(held, include_changed) {
                    Ok(refreshed) => Ok((said::refreshed(refreshed.sites), BTreeSet::new())),
                    Err(Failed::SourceMissing) => Err(said::NO_SOURCE.to_owned()),
                    Err(Failed::Said(said)) => Err(said),
                };
            }
            let cookies = run.cookies()?;
            let said = said::imported(cookies.imported);
            let sites = cookies.sites.iter().cloned().collect::<BTreeSet<_>>();
            Ok((said, sites))
        });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            let _ = this.update(cx, |this, cx| {
                this.browser.imports.asking = None;
                let answer = match done {
                    Ok((said, sites)) => {
                        if !sites.is_empty() {
                            let sites = sites.into_iter().collect();
                            this.browser
                                .imports
                                .memory
                                .imported(&imported_into, &sites, now());
                        }
                        Answer { done: true, said }
                    }
                    Err(said) => Answer { done: false, said },
                };
                let _ = asked::answer(&store, &id, answer);
                cx.notify();
            });
        })
        .detach();
    }
}

/// What a yes to the question does.
#[derive(Debug, Clone)]
pub(in crate::workbench) struct Allowed {
    profile: String,
    family: String,
    directory: Option<String>,
    sites: Vec<String>,
    /// For a refresh, whether the sites that changed here are taken too.
    refresh: Option<bool>,
}
