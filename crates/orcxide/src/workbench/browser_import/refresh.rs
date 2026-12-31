//! "Refresh": the cookies of the sites that were imported into a profile, brought over again from the same profile of
//! the same browser. A site that changed here since is kept, until "Refresh these too".
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/cookies/refresh/browser-cookie-refresh.ts`, `browser-cookie-refresh-targets.ts`,
//! `src/renderer/src/lib/browser/cookies/browser-cookie-refresh.ts`, `browser-cookie-refresh-toast.ts` and the row of
//! `src/renderer/src/components/settings/browser/profiles/BrowserProfileRow.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::{Run, now, record, refusal};
use crate::browser::import::chromium::Refused;
use crate::browser::import::refresh::{Record, Site, Source, Written, changed, differs};
use crate::browser::import::sources;
use crate::browser::profiles::Profile;
use crate::browser::{owner, session};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

/// How many of the sites that were kept are named.
const LISTED_KEPT: usize = 5;

/// What came of a refresh.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Refreshed {
    pub(super) sites: usize,
    kept: Vec<String>,
    warning: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// "Refresh these too".
    IncludeChanged,
    /// "Choose source…", when what was imported from is gone.
    ChooseSource,
}

/// What is said of the last refresh of a profile.
#[derive(Debug, Clone)]
pub(super) struct Notice {
    profile: String,
    lines: Vec<String>,
    action: Option<Action>,
}

/// What a source is called in a line, with the profile it has there.
pub(super) fn labelled(source: &Source, short: bool) -> String {
    let family = sources::chromium(&source.family)
        .map_or_else(|| "Firefox".to_owned(), |browser| browser.label.to_owned());
    let family = match source.family.as_str() {
        "chrome" if short => "Chrome".to_owned(),
        "edge" if short => "Edge".to_owned(),
        _ => family,
    };
    if source.name.is_empty() {
        family
    } else {
        format!("{family} ({})", source.name)
    }
}

fn kept_note(kept: &[String]) -> Option<String> {
    let listed = kept.iter().take(LISTED_KEPT).cloned().collect::<Vec<_>>();
    let mut listed = listed.join(", ");
    if kept.len() > LISTED_KEPT {
        let more = (kept.len() - LISTED_KEPT).to_string();
        listed = trf("{} +{} more", &[&listed, &more]);
    }
    let template = match kept.len() {
        0 => return None,
        1 => "Kept {} site that changed in Orcxide: {}",
        _ => "Kept {} sites that changed in Orcxide: {}",
    };
    Some(trf(template, &[&kept.len().to_string(), &listed]))
}

fn notice(profile: &str, source: &Source, done: Result<Refreshed, Failed>) -> Notice {
    let label = labelled(source, false);
    let (lines, action) = match done {
        Err(Failed::SourceMissing) => (
            vec![
                trf("{} wasn't found", &[&label]),
                tr("Choose where to refresh from.").to_owned(),
            ],
            Some(Action::ChooseSource),
        ),
        Err(Failed::Said(error)) => (vec![error], None),
        Ok(done) => {
            let kept = kept_note(&done.kept);
            let action = kept.is_some().then_some(Action::IncludeChanged);
            let said = match done.sites {
                0 if kept.is_some() || done.warning.is_some() => None,
                0 => Some(tr("Already up to date").to_owned()),
                1 => Some(trf("Refreshed {} site from {}", &["1", &label])),
                more => Some(trf(
                    "Refreshed {} sites from {}",
                    &[&more.to_string(), &label],
                )),
            };
            let lines = [said, kept, done.warning].into_iter().flatten().collect();
            (lines, action)
        }
    };
    Notice {
        profile: profile.to_owned(),
        lines,
        action,
    }
}

/// Why a refresh did not run.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failed {
    SourceMissing,
    Said(String),
}

impl Run {
    /// Bring the recorded sites up to date. Those that changed here are kept, unless `include_changed`.
    pub(super) fn refresh(
        mut self,
        held: Record,
        include_changed: bool,
    ) -> Result<Refreshed, Failed> {
        let target = self.target.clone().map_err(Failed::Said)?;
        let recorded: BTreeSet<String> = held.sites.keys().cloned().collect();
        let said = Failed::Said;
        owner::held_by_this_process(&target).map_err(said)?;
        let mut session = session(&target, self.program.as_deref()).map_err(said)?;
        let before = session.fingerprints(&recorded).map_err(said)?;
        let none = Vec::new();
        #[allow(clippy::cast_precision_loss)]
        let seconds = now() as f64 / 1000.;
        let moved: Vec<String> = held
            .sites
            .iter()
            .filter(|(site, was)| {
                changed(&was.cookies, before.get(*site).unwrap_or(&none), seconds)
            })
            .map(|(site, _)| site.clone())
            .collect();
        let targets: BTreeSet<String> = recorded
            .iter()
            .filter(|site| include_changed || !moved.contains(site))
            .cloned()
            .collect();
        let at = now();
        let mut warning = None;
        let mut imported = false;
        if !targets.is_empty() {
            self.sites = Some(targets.iter().cloned().collect());
            let scratch = target.parent().unwrap_or(&target);
            match self.read(scratch) {
                Ok(read) => {
                    let refused = session.set_cookies(&read.cookies);
                    imported = read.cookies.len() > refused;
                    warning = super::Cookies {
                        undecryptable: read.undecryptable,
                        unreadable_partitions: read.unreadable_partitions,
                        refused,
                        ..super::Cookies::default()
                    }
                    .warning();
                }
                // A source that signed out or expired leaves the cookies here alone.
                Err(Refused::NoCookies | Refused::NoCookiesForSites | Refused::NoValidCookies) => {}
                Err(why) => {
                    return Err(said(refusal(&why, self.label, self.sites.as_deref())));
                }
            }
        }
        let mut after = session.fingerprints(&targets).map_err(said)?;
        let of = |held: &BTreeMap<String, Vec<_>>, site: &str| {
            held.get(site).cloned().unwrap_or_default()
        };
        let refreshed: BTreeSet<&String> = targets
            .iter()
            .filter(|site| differs(&of(&before, site), &of(&after, site), false))
            .collect();
        let renewed = targets
            .iter()
            .filter(|site| imported && differs(&of(&before, site), &of(&after, site), true));
        let mut update: BTreeSet<&String> = refreshed.iter().copied().chain(renewed).collect();
        if include_changed {
            update.extend(moved.iter());
        }
        let sites = update
            .into_iter()
            .map(|site| {
                let imported_at = if refreshed.contains(site) {
                    at
                } else {
                    held.sites.get(site).map_or(at, |was| was.imported_at)
                };
                let cookies = after.remove(site).unwrap_or_default();
                (
                    site.clone(),
                    Site {
                        imported_at,
                        cookies,
                    },
                )
            })
            .collect();
        let count = refreshed.len();
        let written = Written {
            source: held.source,
            full: false,
            at,
            refreshed: true,
            sites,
        };
        // Without the note the same sites are compared with what was held before.
        let _ = record::record(&target, written, true);
        Ok(Refreshed {
            sites: count,
            kept: if include_changed { Vec::new() } else { moved },
            warning,
        })
    }
}

impl Workbench {
    /// What the profile `id` can be refreshed from.
    pub(super) fn refresh_record(&self, id: &str) -> Option<Record> {
        let held = record::read(&self.import_target(id).ok()?)?;
        (!held.sites.is_empty()).then_some(held)
    }

    /// The line of a profile that can be refreshed: "{source} · {scope} · {when}".
    pub(in crate::workbench) fn refresh_summary(&self, id: &str) -> Option<String> {
        let held = self.refresh_record(id)?;
        let scope = match (held.full_import_at, held.sites.len()) {
            (Some(_), _) => tr("all sites").to_owned(),
            (None, 1) => trf("{} site", &["1"]),
            (None, count) => trf("{} sites", &[&count.to_string()]),
        };
        let imported = held.sites.values().map(|site| site.imported_at).max();
        let imported = imported.max(held.full_import_at).unwrap_or_default();
        let at = imported.max(held.refreshed_at.unwrap_or_default());
        let time = since((now() - at) / 1000);
        let when = if held.refreshed_at.is_some_and(|at| at >= imported) {
            trf("refreshed {}", &[&time])
        } else {
            trf("imported {}", &[&time])
        };
        Some(format!(
            "{} · {scope} · {when}",
            labelled(&held.source, false)
        ))
    }

    /// "Refresh from {source}" of the menu of a page.
    pub(in crate::workbench) fn refresh_entry(&self, id: &str) -> Option<String> {
        let held = self.refresh_record(id)?;
        Some(trf("Refresh from {}", &[&labelled(&held.source, true)]))
    }

    pub(in crate::workbench) fn refreshing(&self, id: &str) -> bool {
        self.browser.imports.refreshing.as_deref() == Some(id)
    }

    pub(in crate::workbench) fn refresh_cookies(
        &mut self,
        id: &str,
        include_changed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(held) = self.refresh_record(id) else {
            return;
        };
        if self.browser.imports.refreshing.is_some() {
            return;
        }
        let places = self.browser.imports.places.clone();
        let bus = self.browser.imports.bus.clone();
        let target = self.import_target(id);
        let program = crate::workbench::settings::browser_program();
        self.browser.imports.refreshing = Some(id.to_owned());
        self.browser.imports.refreshed = None;
        cx.notify();
        let source = held.source.clone();
        let done = cx.background_spawn(async move {
            let found = places.map_or_else(Vec::new, |places| sources::detect(&places));
            let (browser, profile) = found
                .iter()
                .find(|browser| browser.family == held.source.family)
                .and_then(|browser| Some((browser, browser.profile(&held.source.directory)?)))
                .ok_or(Failed::SourceMissing)?;
            let run = Run {
                bus,
                family: browser.family,
                label: browser.label,
                directory: profile.directory.clone(),
                name: profile.name.clone(),
                folder: profile.folder.clone(),
                target,
                program,
                sites: None,
                files: super::files::Files::default(),
            };
            run.refresh(held, include_changed)
        });
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let done = done.await;
            let _ = this.update(cx, |this, cx| {
                this.browser.imports.refreshing = None;
                this.browser.imports.refreshed = Some(notice(&id, &source, done));
                cx.notify();
            });
        })
        .detach();
    }

    /// What came of the last refresh, where one was asked: its lines, and what can be done about it.
    pub(in crate::workbench) fn refresh_notice(&self, cx: &Context<Self>) -> Option<Div> {
        let notice = self.browser.imports.refreshed.as_ref()?;
        let profile = notice.profile.clone();
        let action = notice.action.map(|action| {
            let (id, label) = match action {
                Action::IncludeChanged => ("refresh-include", tr("Refresh these too")),
                Action::ChooseSource => ("refresh-choose", tr("Choose source…")),
            };
            button(id, label, false, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.browser.imports.refreshed = None;
                    match action {
                        Action::IncludeChanged => {
                            this.refresh_cookies(&profile, true, cx);
                        }
                        Action::ChooseSource => {
                            let chosen = this.profile_named(&profile);
                            if let Some(chosen) = chosen {
                                this.open_browser_import(chosen, None, window, cx);
                            }
                        }
                    }
                }))
        });
        Some(
            div()
                .debug_selector(|| "refresh-notice".to_owned())
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(cx.theme().muted_foreground)
                        .children(notice.lines.clone()),
                )
                .children(action)
                .child(
                    div()
                        .id("refresh-dismiss")
                        .cursor_pointer()
                        .child("×")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.browser.imports.refreshed = None;
                            cx.notify();
                        })),
                ),
        )
    }

    fn profile_named(&self, id: &str) -> Option<Profile> {
        let (root, old) = self.profile_roots_shown()?;
        let listed = crate::browser::profiles::list(&root, &old);
        listed.into_iter().find(|profile| profile.id == id)
    }
}

/// How long ago, in Orca's short words.
pub(in crate::workbench) fn since(seconds: i64) -> String {
    let (count, template) = match seconds {
        ..60 => return tr("just now").to_owned(),
        60..3600 => (seconds / 60, "{}m ago"),
        3600..86400 => (seconds / 3600, "{}h ago"),
        _ => (seconds / 86400, "{}d ago"),
    };
    trf(template, &[&count.to_string()])
}

#[cfg(test)]
mod tests {
    use super::{Action, Failed, Refreshed, Source, labelled, notice};

    fn source() -> Source {
        Source {
            family: "chrome".to_owned(),
            directory: "Default".to_owned(),
            name: "Person 1".to_owned(),
        }
    }

    #[test]
    fn what_came_of_a_refresh_is_said_as_orca_says_it() {
        let said = |done| notice("default", &source(), done);
        let none = said(Ok(Refreshed::default()));
        assert_eq!(
            (none.lines, none.action),
            (vec!["Already up to date".to_owned()], None)
        );
        let kept = ["a.test", "b.test", "c.test", "d.test", "e.test", "f.test"];
        let some = said(Ok(Refreshed {
            sites: 2,
            kept: kept.map(str::to_owned).to_vec(),
            warning: None,
        }));
        assert_eq!(
            some.lines,
            [
                "Refreshed 2 sites from Google Chrome (Person 1)",
                "Kept 6 sites that changed in Orcxide: a.test, b.test, c.test, d.test, e.test +1 more",
            ]
        );
        assert_eq!(some.action, Some(Action::IncludeChanged));
        let gone = said(Err(Failed::SourceMissing));
        assert_eq!(gone.action, Some(Action::ChooseSource));
        assert_eq!(labelled(&source(), true), "Chrome (Person 1)");
    }
}
