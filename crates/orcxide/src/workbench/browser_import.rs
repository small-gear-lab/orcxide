//! "Import from your browser": the dialog that brings cookies and history of the other browsers of this computer into
//! a profile of the browser.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/renderer/src/components/browser-pane/import/`, `src/renderer/src/lib/browser/cookies/browser-data-import-model.ts`,
//! `src/main/browser/import/` and what `src/shared/browser/cookies/browser-cookie-import-failure-copy.ts` says.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

pub(super) mod asked;
mod extensions;
mod files;
mod folder;
mod offer;
mod refresh;
pub(in crate::workbench) use refresh::since;

use super::dialog::button;
use super::{Overlay, Workbench};
use crate::browser::cookies::{self, Read};
use crate::browser::import::chromium::{self, Refused};
use crate::browser::import::decrypt::Keys;
use crate::browser::import::refresh::{self as record, Site, Source, Written};
use crate::browser::import::secrets::Bus;
use crate::browser::import::sources::{self, Browser, Places};
use crate::browser::import::{history, sign_in, sites};
use crate::browser::passwords::{Summary, Vaults, chromium as logins};
use crate::browser::profiles::{self, DEFAULT, Profile};
use crate::browser::{owner, profile_directory, session};
use crate::i18n::{tr, trf};

/// How many sites are listed; the rest need a search.
const LISTED: usize = 100;

/// What is kept of the import from one run to the next.
#[derive(Default, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Kept {
    /// "Only this site" was chosen last.
    only_page_site: bool,
    /// "Import browser data" of a new tab was closed.
    hint_hidden: bool,
}

/// Where the data of the other browsers is, and what the window keeps of the import.
pub(in crate::workbench) struct Imports {
    /// The request of the command line that is being answered.
    asking: Option<asked::Pending>,
    /// The browsers of this person; none where there is no home directory, and in tests.
    places: Option<Places>,
    bus: Bus,
    /// Where `Kept` is written; nowhere without it.
    file: Option<PathBuf>,
    pub(super) dialog: Option<Box<Dialog>>,
    /// The offer on a sign-in page, and what was answered to it.
    offer: Option<offer::Offer>,
    memory: sign_in::Memory,
    /// The address that was looked at last, and how many were.
    considered: String,
    looks: u64,
    /// The profile whose cookies are being refreshed, and what was said of the last refresh.
    refreshing: Option<String>,
    refreshed: Option<refresh::Notice>,
    /// "Import browser data" of a new tab was closed, as was kept at the start.
    hint_hidden: bool,
    /// When the person last asked something of the page.
    pub(super) touched: SystemTime,
}

impl Default for Imports {
    fn default() -> Self {
        // Tests must not read the browsers, the keyring or the files of whoever runs them.
        let user = !cfg!(test);
        let kept = |name: &str| {
            orcxide_core::Places::of_user()
                .filter(|_| user)
                .map(|places| places.registry.with_file_name(name))
        };
        let mut imports = Self {
            asking: None,
            places: Places::of_environment().filter(|_| user),
            bus: if user { Bus::Session } else { Bus::None },
            file: kept("browser-import.json"),
            hint_hidden: false,
            dialog: None,
            offer: None,
            memory: sign_in::Memory::read(kept("browser-sign-in-import.json")),
            considered: String::new(),
            looks: 0,
            refreshing: None,
            refreshed: None,
            touched: SystemTime::UNIX_EPOCH,
        };
        imports.hint_hidden = imports.kept().hint_hidden;
        imports
    }
}

impl Imports {
    fn kept(&self) -> Kept {
        let read = self.file.as_ref().and_then(|file| std::fs::read(file).ok());
        read.and_then(|read| serde_json::from_slice(&read).ok())
            .unwrap_or_default()
    }

    fn keep(&self, kept: Kept) {
        if let (Some(file), Ok(written)) = (&self.file, serde_json::to_vec(&kept)) {
            // A choice that is not remembered is made again.
            let _ = std::fs::write(file, written);
        }
    }
}

/// Which sites' cookies are read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Scope {
    All,
    /// The site of the page the dialog was opened from.
    Page,
    Chosen(BTreeSet<String>),
}

// One switch each, as in the dialog.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Categories {
    pub(super) passwords: bool,
    pub(super) cookies: bool,
    pub(super) history: bool,
    pub(super) extensions: bool,
}

impl Categories {
    const fn any(self) -> bool {
        self.passwords || self.cookies || self.history || self.extensions
    }
}

/// Only the passwords of a Chromium browser can be read.
fn has_passwords(family: &str) -> bool {
    sources::chromium(family).is_some()
}

/// What came of the passwords.
#[derive(Debug, Clone, Default)]
pub(super) struct Passwords {
    pub(super) added: Summary,
    undecryptable: usize,
}

impl Passwords {
    /// Every one that was found could not be decrypted.
    const fn none_opened(&self) -> bool {
        let opened = self.added.imported + self.added.duplicates + self.added.conflicts;
        opened == 0 && self.undecryptable > 0
    }

    fn warning(&self, browser: &str) -> Option<String> {
        let count = self.undecryptable.to_string();
        (self.undecryptable > 0).then(|| {
            trf(
                if self.undecryptable == 1 {
                    "{} saved password couldn't be decrypted. Export a CSV from {} to import it."
                } else {
                    "{} saved passwords couldn't be decrypted. Export a CSV from {} to import them."
                },
                &[&count, browser],
            )
        })
    }
}

/// What came of the cookies.
#[derive(Debug, Clone, Default)]
pub(super) struct Cookies {
    pub(super) imported: usize,
    undecryptable: usize,
    unreadable_partitions: usize,
    refused: usize,
    /// Entries of an exported file that are not cookies.
    skipped: usize,
    /// The sites that cookies were written for.
    sites: BTreeSet<String>,
}

impl Cookies {
    /// What there is to say beside the count.
    fn warning(&self) -> Option<String> {
        let parts: Vec<String> = [
            (
                self.undecryptable,
                "{} cookie couldn't be decrypted. Try closing the browser or importing a cookie file.",
                "{} cookies couldn't be decrypted. Try closing the browser or importing a cookie file.",
            ),
            (
                self.unreadable_partitions,
                "{} cookie had an unreadable site partition.",
                "{} cookies had unreadable site partitions.",
            ),
            (
                self.refused,
                "{} cookie couldn't be written to the session.",
                "{} cookies couldn't be written to the session.",
            ),
            (
                self.skipped,
                "{} cookie skipped.",
                "{} cookies skipped.",
            ),
        ]
        .into_iter()
        .filter(|(count, ..)| *count > 0)
        .map(|(count, one, more)| counted(count, one, more))
        .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}

/// Milliseconds since 1970.
fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

/// `one` for one, `more` for another count.
fn counted(count: usize, one: &'static str, more: &'static str) -> String {
    trf(if count == 1 { one } else { more }, &[&count.to_string()])
}

/// What came of a run, by category; none of a category that was not asked for.
#[derive(Debug, Clone, Default)]
pub(super) struct Results {
    pub(super) passwords: Option<Result<Passwords, String>>,
    pub(super) cookies: Option<Result<Cookies, String>>,
    pub(super) history: Option<Result<usize, String>>,
    pub(super) extensions: Option<Result<extensions::Added, String>>,
}

impl Results {
    fn failed(&self) -> Categories {
        let cookies = match &self.cookies {
            Some(Ok(cookies)) => cookies.imported == 0 && cookies.warning().is_some(),
            Some(Err(_)) => true,
            None => false,
        };
        let passwords = match &self.passwords {
            Some(Ok(done)) => done.none_opened(),
            Some(Err(_)) => true,
            None => false,
        };
        Categories {
            passwords,
            cookies,
            history: matches!(self.history, Some(Err(_))),
            extensions: match &self.extensions {
                Some(Ok(done)) => done.failed,
                Some(Err(_)) => true,
                None => false,
            },
        }
    }
}

enum Phase {
    Configure,
    Importing,
    /// The extensions are downloaded, and it is asked whether to add them.
    Approving,
    Complete,
}

/// What the row of one category says once it is imported.
#[derive(Default)]
struct Outcome {
    error: Option<String>,
    warning: Option<String>,
    summary: Option<String>,
}

impl Outcome {
    fn row(self, selector: &'static str, icon: IconName, label: &'static str, cx: &App) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (status, color) = match (&self.error, &self.warning) {
            (Some(_), _) => (IconName::CircleX, theme.danger),
            (None, Some(_)) => (IconName::CircleAlert, theme.warning),
            (None, None) => (IconName::CircleCheck, theme.success),
        };
        div()
            .debug_selector(move || selector.to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(icon).size_4().text_color(muted))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr(label)),
                    )
                    .child(Icon::new(status).size_4().text_color(color)),
            )
            .children(self.error.map(|e| div().text_color(theme.danger).child(e)))
            .children(
                self.warning
                    .map(|w| div().text_color(theme.warning).child(w)),
            )
            .children(self.summary.map(|s| div().text_color(muted).child(s)))
    }
}

pub(super) struct Dialog {
    /// The profile that is imported into.
    profile: Profile,
    /// The browsers that were found; none while they are looked for.
    browsers: Option<Vec<Browser>>,
    /// The family and the profile directory of the source.
    source: Option<(&'static str, String)>,
    choosing: bool,
    /// The folder of a browser that is not listed.
    folder: folder::Named,
    /// The exported files that were chosen.
    files: files::Files,
    pub(in crate::workbench) extensions: extensions::Choosing,
    /// What the switches say.
    wanted: Categories,
    /// The site of the page the dialog was opened from.
    page_site: Option<String>,
    scope: Scope,
    sites_open: bool,
    /// The sites of the source, once they are read.
    listed: Option<Result<Vec<(String, usize)>, String>>,
    search: Entity<InputState>,
    _searching: Subscription,
    focus: FocusHandle,
    phase: Phase,
    /// What the run that is or was last under way asked for.
    run: (Categories, Option<Vec<String>>),
    pub(super) results: Results,
    /// Tells it apart from one that was opened before it.
    ticket: u64,
}

impl Dialog {
    /// The browser and profile that are imported from: what was chosen, else the one used last of the first browser.
    fn source(&self) -> Option<(&Browser, &sources::Profile)> {
        let browsers = self.browsers.as_ref()?;
        let of = |family: &str, directory: &str| {
            let browser = browsers.iter().find(|b| b.family == family)?;
            Some((browser, browser.profile(directory)?))
        };
        self.source
            .as_ref()
            .and_then(|(family, directory)| of(family, directory))
            .or_else(|| {
                let first = browsers.first()?;
                of(first.family, &first.selected)
            })
    }

    /// The sites a run reads: none for every site, an empty list while there is nothing to import.
    fn sites(&self) -> Option<Vec<String>> {
        match &self.scope {
            _ if !self.effective().cookies || self.files.cookies.is_some() => None,
            Scope::All => None,
            Scope::Page => Some(self.page_site.iter().cloned().collect()),
            // Ticks count once the list they are of is read.
            Scope::Chosen(chosen) => Some(match &self.listed {
                Some(Ok(_)) => chosen.iter().cloned().collect(),
                _ => Vec::new(),
            }),
        }
    }

    /// What is switched on of what the source has.
    fn effective(&self) -> Categories {
        let has = self.available();
        Categories {
            passwords: self.wanted.passwords && has.passwords,
            cookies: self.wanted.cookies && has.cookies,
            history: self.wanted.history && has.history,
            extensions: self.wanted.extensions && has.extensions,
        }
    }

    /// What the browser or the files that were chosen have.
    fn available(&self) -> Categories {
        let files = &self.files;
        let family = self
            .source()
            .filter(|_| !files.alone)
            .map(|(browser, _)| browser.family);
        Categories {
            passwords: files.passwords.is_some() || family.is_some_and(has_passwords),
            cookies: files.cookies.is_some() || family.is_some_and(|f| f != sources::FOLDER),
            history: family.is_some(),
            extensions: family.is_some()
                && self
                    .source()
                    .is_some_and(|(_, p)| self.extensions.any_of(&p.directory)),
        }
    }

    fn can_import(&self) -> bool {
        self.effective().any() && self.sites().is_none_or(|sites| !sites.is_empty())
    }
}

/// Why cookies could not be read, in Orca's words.
fn refusal(refused: &Refused, browser: &str, sites: Option<&[String]>) -> String {
    match refused {
        Refused::NoDatabase => trf("{} cookies database not found.", &[browser]),
        Refused::CopyFailed => trf(
            "Could not copy {} cookies database. Try closing {} first.",
            &[browser, browser],
        ),
        Refused::NoCookies => trf("No cookies found in {}.", &[browser]),
        Refused::NoCookiesForSites => trf(
            "No cookies found for {}.",
            &[&sites.unwrap_or_default().join(", ")],
        ),
        Refused::NoValidCookies => trf("No valid cookies found in {}.", &[browser]),
        Refused::Unreadable => trf("Could not import cookies from {}.", &[browser]),
    }
}

/// Everything a run needs off the window.
struct Run {
    bus: Bus,
    family: &'static str,
    label: &'static str,
    /// The directory of the source profile and what that is called, for "Refresh".
    directory: String,
    name: String,
    folder: PathBuf,
    /// The directory of the profile that is imported into.
    target: Result<PathBuf, String>,
    program: Option<String>,
    sites: Option<Vec<String>>,
    /// The exported files that are read in place of the browser.
    files: files::Files,
}

impl Run {
    fn read(&self, scratch: &Path) -> Result<Read, Refused> {
        let only = self.sites.as_deref();
        sources::chromium(self.family).map_or_else(
            || cookies::read_firefox(&self.folder.join("cookies.sqlite"), scratch, only),
            |browser| {
                chromium::cookies(&self.folder, scratch, only, || {
                    Keys::new(&self.bus.read(browser))
                })
            },
        )
    }

    fn cookies(&self) -> Result<Cookies, String> {
        let target = self.target.clone()?;
        let scratch = target.parent().unwrap_or(&target);
        let read = match &self.files.cookies {
            Some(file) => files::cookies(file)?,
            None => self
                .read(scratch)
                .map_err(|why| refusal(&why, self.label, self.sites.as_deref()))?,
        };
        let mut done = Cookies {
            undecryptable: read.undecryptable,
            unreadable_partitions: read.unreadable_partitions,
            skipped: self.files.cookies.as_ref().map_or(0, |_| read.skipped),
            ..Cookies::default()
        };
        // With nothing to write no browser is started.
        if !read.cookies.is_empty() {
            owner::held_by_this_process(&target)?;
            let mut session = session(&target, self.program.as_deref())?;
            done.refused = session.set_cookies(&read.cookies);
            done.imported = read.cookies.len() - done.refused;
            done.sites = read
                .cookies
                .iter()
                .filter_map(|cookie| sites::site(cookie["domain"].as_str()?))
                .collect();
            // There is no browser to refresh a file from.
            if done.imported > 0 && self.files.cookies.is_none() {
                // The cookies are imported whether or not "Refresh" can be offered for them.
                let _ = self.note_for_refresh(&mut session, &target, &done.sites);
            }
        }
        Ok(done)
    }

    /// Read the saved passwords of the source into the vault of the profile `id`.
    fn passwords(&self, vaults: &Vaults, id: &str) -> Result<Passwords, String> {
        if let Some(file) = &self.files.passwords {
            return files::passwords(file, vaults, id);
        }
        let target = self.target.clone()?;
        let scratch = target.parent().unwrap_or(&target);
        let browser = sources::chromium(self.family).ok_or_else(|| {
            trf(
                "Passwords can't be imported directly from {}.",
                &[self.label],
            )
        })?;
        let read = logins::read(&self.folder, scratch, || Keys::new(&self.bus.read(browser)))
            .map_err(|why| match why {
                logins::Refused::NotFound => trf("No saved passwords found in {}.", &[self.label]),
                logins::Refused::CopyFailed => trf("Make sure {} is fully closed", &[self.label]),
                logins::Refused::ReadFailed => {
                    trf("Could not read {} saved passwords.", &[self.label])
                }
            })?;
        // With nothing to keep, no key is made.
        let added = if read.rows.is_empty() {
            Summary::default()
        } else {
            vaults
                .import(id, &read.rows)
                .map_err(|_| tr("Passwords couldn't be imported").to_owned())?
        };
        Ok(Passwords {
            added,
            undecryptable: read.undecryptable,
        })
    }

    fn source_record(&self) -> Source {
        Source {
            family: self.family.to_owned(),
            directory: self.directory.clone(),
            name: self.name.clone(),
        }
    }

    /// Note what was imported, for "Refresh" to bring the same sites up to date.
    fn note_for_refresh(
        &self,
        session: &mut crate::browser::Session,
        target: &Path,
        imported: &BTreeSet<String>,
    ) -> Result<(), String> {
        let asked = self.sites.as_deref();
        let sites: BTreeSet<String> = imported
            .iter()
            .filter(|site| asked.is_none_or(|asked| asked.contains(site)))
            .cloned()
            .collect();
        if sites.is_empty() {
            return Ok(());
        }
        let at = now();
        let mut held = session.fingerprints(&sites)?;
        let sites = sites
            .into_iter()
            .map(|site| {
                let cookies = held.remove(&site).unwrap_or_default();
                (
                    site,
                    Site {
                        imported_at: at,
                        cookies,
                    },
                )
            })
            .collect();
        let written = Written {
            source: self.source_record(),
            full: asked.is_none(),
            at,
            refreshed: false,
            sites,
        };
        record::record(target, written, false)
    }

    fn history(&self) -> Result<Vec<crate::browser::history::Visit>, String> {
        let target = self.target.clone()?;
        let scratch = target.parent().unwrap_or(&target);
        // A folder that was named says what it is of by what it holds.
        let chromium = sources::chromium(self.family).is_some()
            || self.family == sources::FOLDER && self.folder.join("History").is_file();
        let (file, format) = if chromium {
            (self.folder.join("History"), history::Format::Chromium)
        } else {
            (self.folder.join("places.sqlite"), history::Format::Firefox)
        };
        history::read(&file, format, scratch).map_err(|why| match why {
            history::Refused::NotFound => trf("No browsing history found in {}.", &[self.label]),
            history::Refused::Locked => trf("Make sure {} is fully closed", &[self.label]),
            history::Refused::Unreadable => {
                trf("Could not read {} browsing history.", &[self.label])
            }
        })
    }
}

impl Workbench {
    /// Open the dialog for the profile `id`; `page` is the address of the page it is opened from.
    pub(super) fn open_browser_import(
        &mut self,
        profile: Profile,
        page: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page_site = page.and_then(|url| {
            let rest = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))?;
            let host = rest.split(['/', '?', '#']).next()?;
            let host = host.rsplit('@').next()?;
            let port = host.rfind(':').filter(|&at| !host[at..].contains(']'));
            sites::site(&host[..port.unwrap_or(host.len())])
        });
        let scope = if page_site.is_some() && self.browser.imports.kept().only_page_site {
            Scope::Page
        } else {
            Scope::All
        };
        let search = cx.new(|cx| InputState::new(window, cx));
        let searching = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let folder = folder::Named::new(window, cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let ticket = self.next_id();
        self.browser.imports.dialog = Some(Box::new(Dialog {
            profile,
            browsers: None,
            source: None,
            choosing: false,
            folder,
            files: files::Files::default(),
            extensions: extensions::Choosing::default(),
            wanted: Categories {
                passwords: true,
                cookies: true,
                history: true,
                extensions: true,
            },
            page_site,
            scope,
            sites_open: false,
            listed: None,
            search,
            _searching: searching,
            focus,
            phase: Phase::Configure,
            run: (
                Categories {
                    passwords: false,
                    cookies: false,
                    history: false,
                    extensions: false,
                },
                None,
            ),
            results: Results::default(),
            ticket,
        }));
        let places = self.browser.imports.places.clone();
        let found = cx.background_spawn(async move {
            places.map_or_else(Vec::new, |places| sources::detect(&places))
        });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(dialog) = this
                    .browser
                    .imports
                    .dialog
                    .as_mut()
                    .filter(|d| d.ticket == ticket)
                {
                    // With no browser to choose from, the folder is what there is.
                    dialog.folder.open = found.is_empty();
                    dialog.browsers = Some(found);
                    cx.notify();
                    this.list_import_extensions(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// "From another browser…" of the saved passwords: the dialog with only those switched on.
    pub(super) fn open_password_import(
        &mut self,
        profile: Profile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_browser_import(profile, None, window, cx);
        if let Some(dialog) = &mut self.browser.imports.dialog {
            dialog.wanted = Categories {
                passwords: true,
                cookies: false,
                history: false,
                extensions: false,
            };
        }
    }

    /// Close the dialog, unless it is importing.
    fn close_browser_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let idle = self
            .browser
            .imports
            .dialog
            .as_ref()
            .is_some_and(|d| !matches!(d.phase, Phase::Importing));
        if idle {
            // Closing the question says no to it.
            if let Some(dialog) = &mut self.browser.imports.dialog {
                extensions::discard(std::mem::take(&mut dialog.extensions.staged));
            }
            self.browser.imports.dialog = None;
            if self.overlay != Some(Overlay::Settings) {
                self.focus_active(window, cx);
            }
            cx.notify();
        }
    }

    fn change_import(&mut self, change: impl FnOnce(&mut Dialog), cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.browser.imports.dialog
            && !matches!(dialog.phase, Phase::Importing)
        {
            change(dialog);
            cx.notify();
        }
    }

    fn choose_source(&mut self, family: &'static str, directory: String, cx: &mut Context<Self>) {
        self.change_import(
            |dialog| {
                dialog.source = Some((family, directory));
                dialog.choosing = false;
                dialog.listed = None;
                dialog.files = files::Files::default();
                // Ticks are of one source's list.
                if matches!(dialog.scope, Scope::Chosen(_)) {
                    dialog.scope = Scope::Chosen(dialog.page_site.iter().cloned().collect());
                }
            },
            cx,
        );
        self.list_import_sites(cx);
        self.list_import_extensions(cx);
    }

    fn scope_import(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self
            .browser
            .imports
            .dialog
            .as_ref()
            .is_some_and(|d| d.page_site.is_some())
            && !matches!(scope, Scope::Chosen(_))
        {
            let mut kept = self.browser.imports.kept();
            kept.only_page_site = scope == Scope::Page;
            self.browser.imports.keep(kept);
        }
        self.change_import(|dialog| dialog.scope = scope, cx);
        self.list_import_sites(cx);
    }

    /// Read the sites of the source, once someone asks to choose.
    fn list_import_sites(&self, cx: &Context<Self>) {
        let Some(dialog) = &self.browser.imports.dialog else {
            return;
        };
        if !matches!(dialog.scope, Scope::Chosen(_)) || dialog.listed.is_some() {
            return;
        }
        let Some((browser, profile)) = dialog.source() else {
            return;
        };
        let (family, label, folder, directory) = (
            browser.family,
            browser.label,
            profile.folder.clone(),
            profile.directory.clone(),
        );
        let ticket = dialog.ticket;
        let target = self.import_target(&dialog.profile.id);
        let listed = cx.background_spawn(async move {
            let target = target?;
            let scratch = target.parent().unwrap_or(&target);
            let found = if sources::chromium(family).is_some() {
                chromium::cookie_sites(&folder, scratch)
            } else {
                chromium::Snapshot::take(&folder.join("cookies.sqlite"), scratch)
                    .ok_or(Refused::CopyFailed)
                    .and_then(|snapshot| {
                        snapshot
                            .open()
                            .and_then(|database| chromium::hosts(&database, "moz_cookies", "host"))
                            .map_err(|_| Refused::Unreadable)
                    })
            };
            found.map_err(|why| refusal(&why, label, None))
        });
        cx.spawn(async move |this, cx| {
            let listed = listed.await;
            let _ = this.update(cx, |this, cx| {
                let Some(dialog) = this
                    .browser
                    .imports
                    .dialog
                    .as_mut()
                    .filter(|d| d.ticket == ticket)
                else {
                    return;
                };
                if dialog
                    .source()
                    .is_none_or(|(_, p)| p.directory != directory)
                {
                    return;
                }
                // Ticks of sites that have no cookies here are dropped, so that the count is of what can be read.
                if let (Scope::Chosen(chosen), Ok(listed)) = (&mut dialog.scope, &listed) {
                    chosen.retain(|site| listed.iter().any(|(found, _)| found == site));
                }
                dialog.listed = Some(listed);
                cx.notify();
            });
        })
        .detach();
    }

    /// The directory of the profile `id` of the browser.
    pub(super) fn import_target(&self, id: &str) -> Result<PathBuf, String> {
        match &self.settings.profiles.roots {
            Some((root, _)) => Ok(root.join(id)),
            None => profile_directory(Some(id), super::settings::browser_program().as_deref()),
        }
    }

    fn run_import(
        &mut self,
        wanted: Categories,
        chosen: Option<Vec<String>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.browser.imports.dialog else {
            return;
        };
        let source = dialog.source().filter(|_| !dialog.files.alone);
        if source.is_none() && !dialog.files.any() {
            return;
        }
        let (family, label, folder, directory, name) =
            source.map_or_else(Default::default, |(browser, profile)| {
                (
                    browser.family,
                    browser.label,
                    profile.folder.clone(),
                    profile.directory.clone(),
                    profile.name.clone(),
                )
            });
        let named = format!("{label} ({name})");
        let files = dialog.files.clone();
        let asked_for = if wanted.extensions {
            dialog.extensions.ticked(&directory)
        } else {
            Vec::new()
        };
        let (id, ticket) = (dialog.profile.id.clone(), dialog.ticket);
        dialog.phase = Phase::Importing;
        dialog.run = (wanted, chosen.clone());
        dialog.choosing = false;
        let run = Run {
            bus: self.browser.imports.bus.clone(),
            family,
            label,
            directory,
            name,
            folder,
            target: self.import_target(&id),
            program: super::settings::browser_program(),
            sites: chosen,
            files,
        };
        let from_file = run.files.cookies.is_some();
        let vaults = self.settings.passwords.vaults.clone();
        let of = id.clone();
        let done = cx.background_spawn(async move {
            let extensions = wanted.extensions.then(|| {
                let target = run.target.clone()?;
                let version =
                    crate::browser::major_of(run.program.as_deref()).ok_or_else(|| {
                        tr("no Chromium is installed: set browser.program").to_owned()
                    })?;
                Ok::<_, String>(extensions::download(
                    &["curl"],
                    &target,
                    version,
                    &asked_for,
                ))
            });
            (
                wanted.passwords.then(|| run.passwords(&vaults, &of)),
                wanted.cookies.then(|| run.cookies()),
                wanted.history.then(|| run.history()),
                extensions,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let (passwords, cookies, visits, added) = done.await;
            let _ = this.update(cx, |this, cx| {
                let history = visits.map(|visits| {
                    let visits = visits?;
                    this.read_history();
                    this.merge_history(visits)
                });
                if passwords.is_some() {
                    this.settings.passwords.changed();
                }
                if let Some(Ok(done)) = &cookies
                    && done.imported > 0
                {
                    if !from_file {
                        this.note_import_source(&id, &named);
                    }
                    this.browser
                        .imports
                        .memory
                        .imported(&id, &done.sites, now());
                }
                let results = Results {
                    passwords,
                    cookies,
                    history,
                    extensions: None,
                };
                this.show_results(ticket, results, added);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Show what came of the run `ticket`, and ask about the extensions that were downloaded.
    fn show_results(&mut self, ticket: u64, results: Results, added: extensions::Downloaded) {
        let dialog = self.browser.imports.dialog.as_mut();
        let Some(dialog) = dialog.filter(|d| d.ticket == ticket) else {
            // The dialog is gone: nobody can say yes.
            if let Some(Ok((staged, _))) = added {
                extensions::discard(staged);
            }
            return;
        };
        let held = &mut dialog.results;
        held.passwords = results.passwords.or_else(|| held.passwords.take());
        held.cookies = results.cookies.or_else(|| held.cookies.take());
        held.history = results.history.or_else(|| held.history.take());
        dialog.phase = Phase::Complete;
        if let Some(added) = added {
            held.extensions = Some(added.map(|(staged, added)| {
                if !staged.is_empty() {
                    dialog.phase = Phase::Approving;
                }
                dialog.extensions.staged = staged;
                added
            }));
        }
    }

    /// The question as a finished download leaves it.
    #[cfg(test)]
    pub(super) fn ask_about_extensions(
        &mut self,
        staged: Vec<crate::browser::extensions::store::Staged>,
    ) {
        let ticket = self.browser.imports.dialog.as_ref().map_or(0, |d| d.ticket);
        let added = Some(Ok((staged, extensions::Added::default())));
        self.show_results(ticket, Results::default(), added);
    }

    /// The cookies of the profile `id` are gone; with `removed`, the profile is.
    pub(super) fn forget_imports(&mut self, id: &str, removed: bool) {
        self.browser.imports.memory.forget(id, removed);
        if let Ok(directory) = self.import_target(id) {
            record::forget(&directory);
        }
        self.browser.imports.refreshed = None;
    }

    fn note_import_source(&self, id: &str, named: &str) {
        if let Some((root, _)) = self.profile_roots_shown() {
            profiles::keep_source(&root, id, Some(named));
        }
    }

    /// The profile that new tabs of the browser are of.
    pub(super) fn used_profile(&self) -> Option<Profile> {
        let (root, old) = self.profile_roots_shown()?;
        let used = self
            .settings
            .files
            .as_ref()
            .and_then(|files| {
                crate::config::Config::load_from(Some(&files.user), &files.managed).ok()
            })
            .or_else(|| crate::config::Config::load().ok())
            .and_then(|config| config.browser.profile)
            .unwrap_or_else(|| DEFAULT.to_owned());
        profiles::list(&root, &old)
            .into_iter()
            .find(|profile| profile.id == used)
    }

    pub(super) fn browser_import_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let dialog = self.browser.imports.dialog.as_deref()?;
        let body = match dialog.phase {
            Phase::Complete => Self::import_results(dialog, cx),
            Phase::Approving => Self::extension_question(dialog, cx),
            Phase::Configure | Phase::Importing => Self::import_choices(dialog, cx),
        };
        Some(
            div()
                .debug_selector(|| "browser-import".to_owned())
                .track_focus(&dialog.focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_browser_import(window, cx);
                    }
                }))
                .child(body)
                .into_any_element(),
        )
    }

    /// "Import browser data" on an empty tab, until it is closed: importing again stays one press away.
    pub(super) fn import_hint(&self, cx: &Context<Self>) -> Option<Div> {
        let blank = self.page_address() == "about:blank";
        // Nothing is imported into the browser of an SSH host.
        if !blank || self.browser_is_routed() || self.browser.imports.hint_hidden {
            return None;
        }
        let theme = cx.theme();
        let import = button("import-hint", tr("Import browser data"), false, cx)
            .debug_selector(|| "import-hint".to_owned())
            .bg(theme.background)
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(profile) = this.tab_profile() {
                    this.open_browser_import(profile, None, window, cx);
                }
            }));
        let hide = div()
            .id("import-hint-hide")
            .debug_selector(|| "import-hint-hide".to_owned())
            .cursor_pointer()
            .text_color(theme.muted_foreground)
            .tooltip(|window, cx| Tooltip::new(tr("Hide Hint")).build(window, cx))
            .child(Icon::new(IconName::X).size_3p5())
            .on_click(cx.listener(|this, _, _, cx| {
                this.browser.imports.hint_hidden = true;
                let mut kept = this.browser.imports.kept();
                kept.hint_hidden = true;
                this.browser.imports.keep(kept);
                cx.notify();
            }));
        let row = div()
            .flex()
            .items_center()
            .gap_1()
            .occlude()
            .child(import)
            .child(hide);
        Some(
            div()
                .absolute()
                .bottom_8()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(row),
        )
    }

    /// The title of the dialog that is open.
    pub(super) fn browser_import_title(&self) -> &'static str {
        match self.browser.imports.dialog.as_deref().map(|d| &d.phase) {
            Some(Phase::Complete) => tr("Import complete"),
            _ => tr("Import from your browser"),
        }
    }

    fn import_choices(dialog: &Dialog, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let importing = matches!(dialog.phase, Phase::Importing);
        let ready = dialog.can_import() && !importing;
        let footer = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .pt_2()
            .child(Self::exported_file_link(importing, cx))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("import-cancel", tr("Cancel"), false, cx)
                            .debug_selector(|| "import-cancel".to_owned())
                            .when(importing, |cancel| cancel.opacity(0.5))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_browser_import(window, cx);
                            })),
                    )
                    .child(
                        button(
                            "import-submit",
                            if importing {
                                tr("Importing…")
                            } else {
                                tr("Import")
                            },
                            true,
                            cx,
                        )
                        .debug_selector(|| "import-submit".to_owned())
                        .when(!ready, |submit| submit.opacity(0.5))
                        .when(ready, |submit| {
                            submit.on_click(cx.listener(|this, _, window, cx| {
                                let Some(dialog) = &this.browser.imports.dialog else {
                                    return;
                                };
                                let (wanted, chosen) = (dialog.effective(), dialog.sites());
                                this.run_import(wanted, chosen, window, cx);
                            }))
                        }),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_color(muted)
                    .child(tr("Choose data to bring over to the built-in browser")),
            )
            .child(Self::import_from_row(dialog, cx))
            .child(Self::another_browser_row(dialog, cx))
            .children(Self::folder_panel(dialog, cx))
            .children(Self::export_problem(dialog, cx))
            .child(Self::import_categories(dialog, cx))
            .children(Self::export_notes(dialog, cx))
            .child(footer)
    }

    fn import_from_row(dialog: &Dialog, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let Some((browser, profile)) = dialog.source().filter(|_| !dialog.files.alone) else {
            if dialog.files.alone {
                return Self::file_source_row(dialog, cx);
            }
            let said = if dialog.browsers.is_some() {
                tr("No supported browsers found on this device.")
            } else {
                tr("Looking for installed browsers…")
            };
            return div()
                .p_4()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .text_color(muted)
                .child(said);
        };
        let chosen = div()
            .id("import-source")
            .debug_selector(|| "import-source".to_owned())
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .cursor_pointer()
            .child(div().font_weight(FontWeight::MEDIUM).child(browser.label))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(muted)
                    .child(profile.name.clone()),
            )
            .child(Icon::new(IconName::ChevronDown).size_3p5())
            .on_click(cx.listener(|this, _, _, cx| {
                this.change_import(|dialog| dialog.choosing = !dialog.choosing, cx);
            }));
        let options = dialog.choosing.then(|| {
            let browsers = dialog.browsers.as_deref().unwrap_or_default();
            let rows =
                browsers
                    .iter()
                    .flat_map(|browser| browser.profiles.iter().map(move |p| (browser, p)))
                    .enumerate()
                    .map(|(at, (browser, profile))| {
                        let (family, directory) = (browser.family, profile.directory.clone());
                        div()
                            .id(("import-option", at))
                            .debug_selector(move || format!("import-option-{at}"))
                            .flex()
                            .gap_2()
                            .px_3()
                            .py_1()
                            .cursor_pointer()
                            .hover(|row| row.bg(theme.secondary))
                            .child(browser.label)
                            .child(div().text_color(muted).child(profile.name.clone()))
                            .children(profile.account.as_ref().map(|account| {
                                div().text_color(muted).child(format!("· {account}"))
                            }))
                            .children((browser.family == sources::FOLDER).then(|| {
                                div()
                                    .text_color(muted)
                                    .child(dialog.folder.said_of(&profile.directory))
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.choose_source(family, directory.clone(), cx);
                            }))
                    });
            div()
                .id("import-options")
                .max_h_40()
                .overflow_y_scroll()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .children(rows)
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_none().text_color(muted).child(tr("From")))
                    .child(chosen),
            )
            .children(options)
    }

    fn category_row(
        selector: &'static str,
        icon: IconName,
        label: &'static str,
        muted: Hsla,
    ) -> Div {
        div()
            .debug_selector(move || selector.to_owned())
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .child(Icon::new(icon).size_4().text_color(muted))
            .child(div().font_weight(FontWeight::MEDIUM).child(tr(label)))
    }

    /// The switch of a category, or what turns while it is imported.
    fn category_switch(
        dialog: &Dialog,
        (id, on, blocked): (&'static str, bool, bool),
        running: bool,
        toggle: fn(&mut Categories, bool),
        cx: &Context<Self>,
    ) -> AnyElement {
        let importing = matches!(dialog.phase, Phase::Importing);
        if importing && running {
            return Icon::new(IconName::LoaderCircle)
                .size_4()
                .text_color(cx.theme().muted_foreground)
                .into_any_element();
        }
        div()
            .debug_selector(move || id.to_owned())
            .child(
                Switch::new(id)
                    .checked(on)
                    .disabled(importing || dialog.source().is_none() || blocked)
                    .small()
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.change_import(|dialog| toggle(&mut dialog.wanted, checked), cx);
                    })),
            )
            .into_any_element()
    }

    /// What is said of the sites beside "Cookies".
    fn sites_summary(dialog: &Dialog, cx: &Context<Self>) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let summary = match &dialog.scope {
            Scope::Chosen(chosen) => counted(chosen.len(), "{} site", "{} sites"),
            Scope::Page => dialog.page_site.clone().unwrap_or_default(),
            Scope::All => tr("All sites").to_owned(),
        };
        div()
            .id("import-sites")
            .debug_selector(|| "import-sites".to_owned())
            .flex()
            .items_center()
            .gap_0p5()
            .cursor_pointer()
            .text_color(muted)
            .child(summary)
            .child(
                Icon::new(if dialog.sites_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size_3(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.change_import(|dialog| dialog.sites_open = !dialog.sites_open, cx);
            }))
    }

    /// The row of the extensions, with how many are ticked and its switch, and the ticks under it.
    fn extensions_row(dialog: &Dialog, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let on = dialog.effective().extensions;
        let row = Self::category_row("import-extensions", IconName::Puzzle, "Extensions", muted)
            .children(on.then(|| Self::extensions_summary(dialog, cx)))
            .child(div().flex_1())
            .child(Self::category_switch(
                dialog,
                ("import-extensions-switch", on, false),
                dialog.run.0.extensions,
                |wanted, on| wanted.extensions = on,
                cx,
            ));
        div()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(row)
            .children(Self::extension_choices(dialog, cx))
    }

    fn import_categories(dialog: &Dialog, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let has_source = dialog.source().is_some() && !dialog.files.alone;
        let has = dialog.available();
        let effective = dialog.effective();
        let row = |selector, icon, label| Self::category_row(selector, icon, label, muted);
        let switch = |id, on, blocked, running, toggle| {
            Self::category_switch(dialog, (id, on, blocked), running, toggle, cx)
        };
        let summary = (effective.cookies && dialog.files.cookies.is_none())
            .then(|| Self::sites_summary(dialog, cx));
        let chromium = has.passwords || (!has_source && !dialog.files.alone);
        let note = (!chromium && !dialog.files.alone).then(|| {
            div()
                .text_xs()
                .text_color(muted)
                .child(tr("Chromium browsers only"))
        });
        let folder = !dialog.files.alone
            && dialog
                .source()
                .is_some_and(|(browser, _)| browser.family == sources::FOLDER);
        let count = |file: &Option<crate::browser::import::file::Chosen>, one, more| {
            file.as_ref().map(|file| {
                div()
                    .text_color(muted)
                    .child(counted(file.count, one, more))
            })
        };
        let passwords = row("import-passwords", IconName::KeyRound, "Saved passwords")
            .children(note)
            .children(count(
                &dialog.files.passwords,
                "{} password",
                "{} passwords",
            ))
            .child(div().flex_1())
            .child(switch(
                "import-passwords-switch",
                dialog.wanted.passwords && chromium,
                !has.passwords,
                dialog.run.0.passwords,
                |wanted, on| wanted.passwords = on,
            ));
        let cookies = row("import-cookies", IconName::Cookie, "Cookies")
            .children(summary)
            .children(count(&dialog.files.cookies, "{} cookie", "{} cookies"))
            .child(div().flex_1())
            .child(switch(
                "import-cookies-switch",
                effective.cookies || (!has_source && !dialog.files.alone && dialog.wanted.cookies),
                !has.cookies,
                dialog.run.0.cookies,
                |wanted, on| wanted.cookies = on,
            ));
        let history = row(
            "import-history",
            IconName::RotateCcwClock,
            "Browsing history",
        )
        .children(folder.then(|| {
            let directory = dialog.source().map_or("", |(_, p)| p.directory.as_str());
            div()
                .debug_selector(|| "import-pages".to_owned())
                .text_color(muted)
                .child(dialog.folder.said_of(directory))
        }))
        .child(div().flex_1())
        .child(switch(
            "import-history-switch",
            dialog.wanted.history,
            false,
            dialog.run.0.history,
            |wanted, on| wanted.history = on,
        ));
        let sites = (dialog.sites_open
            && effective.cookies
            && has_source
            && dialog.files.cookies.is_none())
        .then(|| Self::import_site_picker(dialog, cx));
        // Of exported files, only what they hold is listed.
        let alone = dialog.files.alone;
        let listed = |held: bool, row: Div| (!alone || held).then_some(row);
        let cookies = cookies.when(!alone || has.passwords, |row| {
            row.border_t_1().border_color(theme.border)
        });
        div()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .children(listed(has.passwords, passwords))
            .children(listed(has.cookies, cookies))
            .children(sites)
            .children(listed(
                false,
                history.border_t_1().border_color(theme.border),
            ))
            .children(has.extensions.then(|| Self::extensions_row(dialog, cx)))
    }

    fn import_site_picker(dialog: &Dialog, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let mode = |id: &'static str, label: String, on: bool, to: Scope| {
            button(id, label, on, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.scope_import(to.clone(), cx);
                }))
        };
        let chosen = match &dialog.scope {
            Scope::Chosen(chosen) => Some(chosen),
            _ => None,
        };
        let modes = div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().text_color(muted).child(tr("Sites")))
            .child(mode(
                "import-all-sites",
                tr("All sites").to_owned(),
                dialog.scope == Scope::All,
                Scope::All,
            ))
            .children(dialog.page_site.clone().map(|site| {
                mode(
                    "import-page-site",
                    site,
                    dialog.scope == Scope::Page,
                    Scope::Page,
                )
            }))
            .child(mode(
                "import-choose-sites",
                tr("Choose…").to_owned(),
                chosen.is_some(),
                Scope::Chosen(
                    chosen
                        .cloned()
                        .unwrap_or_else(|| dialog.page_site.iter().cloned().collect()),
                ),
            ));
        let picker = div().flex().flex_col().gap_1().px_3().pb_2().child(modes);
        let Some(chosen) = chosen else {
            return picker;
        };
        let rows = Self::import_site_rows(dialog, chosen, cx);
        let mut count = counted(chosen.len(), "{} site chosen.", "{} sites chosen.");
        if chosen.len() >= sites::MOST_SITES {
            let most = sites::MOST_SITES.to_string();
            count = format!(
                "{} {count}",
                trf("You can choose up to {} sites.", &[&most])
            );
        }
        picker
            .child(
                Input::new(&dialog.search)
                    .small()
                    .prefix(Icon::new(IconName::Search).size_3p5()),
            )
            .child(
                div()
                    .id("import-site-list")
                    .max_h_40()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(div().text_color(muted).child(count))
            .child(div().text_color(muted).child(tr(
                "Sites that sign in through another site, like Google, need that site too.",
            )))
    }

    /// The sites that can be ticked, or what there is to say instead of them.
    fn import_site_rows(
        dialog: &Dialog,
        chosen: &BTreeSet<String>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let label = dialog.source().map_or("", |(browser, _)| browser.label);
        let needle = dialog.search.read(cx).value().trim().to_lowercase();
        let said = |text: String| div().text_color(muted).child(text).into_any_element();
        match &dialog.listed {
            None => vec![said(tr("Reading sites…").to_owned())],
            Some(Err(problem)) => vec![
                div()
                    .text_color(theme.danger)
                    .child(problem.clone())
                    .into_any_element(),
            ],
            Some(Ok(listed)) => {
                let matching: Vec<&(String, usize)> = listed
                    .iter()
                    .filter(|(site, _)| site.contains(&needle))
                    .collect();
                // A tick past the limit stays listed, so that every chosen site can be seen.
                let visible: Vec<&&(String, usize)> = matching
                    .iter()
                    .enumerate()
                    .filter(|(at, (site, _))| *at < LISTED || chosen.contains(site))
                    .map(|(_, entry)| entry)
                    .collect();
                let full = chosen.len() >= sites::MOST_SITES;
                let mut rows: Vec<AnyElement> = visible
                    .iter()
                    .enumerate()
                    .map(|(at, entry)| {
                        let (site, count) = (entry.0.clone(), entry.1);
                        let ticked = chosen.contains(&site);
                        let name = site.clone();
                        div()
                            .debug_selector(move || format!("import-site-{at}"))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Checkbox::new(("import-site", at))
                                    .label(name)
                                    .checked(ticked)
                                    .disabled(full && !ticked)
                                    .on_click(cx.listener(move |this, ticked: &bool, _, cx| {
                                        let (site, ticked) = (site.clone(), *ticked);
                                        this.change_import(
                                            |dialog| {
                                                if let Scope::Chosen(chosen) = &mut dialog.scope {
                                                    if ticked {
                                                        chosen.insert(site);
                                                    } else {
                                                        chosen.remove(&site);
                                                    }
                                                }
                                            },
                                            cx,
                                        );
                                    })),
                            )
                            .child(div().flex_1())
                            .child(div().text_color(muted).child(count.to_string()))
                            .into_any_element()
                    })
                    .collect();
                if visible.is_empty() {
                    rows.push(said(if listed.is_empty() {
                        trf("No sites with cookies in {}", &[label])
                    } else {
                        tr("No matching sites").to_owned()
                    }));
                }
                if matching.len() > visible.len() {
                    rows.push(said(trf(
                        "Showing {} of {} sites. Search to find more.",
                        &[&visible.len().to_string(), &matching.len().to_string()],
                    )));
                }
                rows
            }
        }
    }

    /// "Try again" for one category that failed.
    fn import_again(
        selector: &'static str,
        failed: bool,
        only: Categories,
        cx: &Context<Self>,
    ) -> Option<Div> {
        failed.then(|| {
            div().flex().justify_end().child(
                button(selector, tr("Try again"), false, cx)
                    .debug_selector(move || selector.to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(dialog) = &this.browser.imports.dialog else {
                            return;
                        };
                        let chosen = dialog.run.1.clone();
                        this.run_import(only, chosen, window, cx);
                    })),
            )
        })
    }

    /// What came of each category that was asked for, a row each.
    fn import_result_rows(dialog: &Dialog, cx: &Context<Self>) -> [Option<Div>; 4] {
        let browser = dialog
            .source()
            .filter(|_| !dialog.files.alone)
            .map_or("", |(browser, _)| browser.label);
        let passwords = dialog
            .results
            .passwords
            .as_ref()
            .map(|result| match result {
                Ok(done) => {
                    let warning = done.warning(browser);
                    let failed = done.none_opened();
                    let summary = (!failed).then(|| {
                        counted(
                            done.added.imported,
                            "{} password added",
                            "{} passwords added",
                        )
                    });
                    let error = warning.clone().filter(|_| failed);
                    Outcome {
                        error,
                        warning: warning.filter(|_| !failed),
                        summary,
                    }
                }
                Err(problem) => Outcome {
                    error: Some(problem.clone()),
                    ..Outcome::default()
                },
            });
        let cookies = dialog.results.cookies.as_ref().map(|result| match result {
            Ok(done) => {
                let warning = done.warning();
                // Nothing imported and something to say is a failure.
                let failed = done.imported == 0 && warning.is_some();
                let summary = (!failed)
                    .then(|| counted(done.imported, "{} cookie imported", "{} cookies imported"));
                let error = warning.clone().filter(|_| failed);
                Outcome {
                    error,
                    warning: warning.filter(|_| !failed),
                    summary,
                }
            }
            Err(problem) => Outcome {
                error: Some(problem.clone()),
                ..Outcome::default()
            },
        });
        let history = dialog.results.history.as_ref().map(|result| match result {
            Ok(count) => Outcome {
                summary: Some(counted(*count, "{} page imported", "{} pages imported")),
                ..Outcome::default()
            },
            Err(problem) => Outcome {
                error: Some(problem.clone()),
                ..Outcome::default()
            },
        });
        [
            passwords.map(|said| {
                said.row(
                    "import-passwords-result",
                    IconName::KeyRound,
                    "Saved passwords",
                    cx,
                )
            }),
            cookies.map(|said| said.row("import-cookies-result", IconName::Cookie, "Cookies", cx)),
            history.map(|said| {
                said.row(
                    "import-history-result",
                    IconName::RotateCcwClock,
                    "Browsing history",
                    cx,
                )
            }),
            dialog.results.extensions.as_ref().map(|result| {
                let said = match result {
                    Ok(done) => extensions::outcome(done),
                    Err(problem) => Outcome {
                        error: Some(problem.clone()),
                        ..Outcome::default()
                    },
                };
                said.row(
                    "import-extensions-result",
                    IconName::Puzzle,
                    "Extensions",
                    cx,
                )
            }),
        ]
    }

    fn import_results(dialog: &Dialog, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let [passwords, cookies, history, extensions] = Self::import_result_rows(dialog, cx);
        let source = dialog.source().filter(|_| !dialog.files.alone);
        let subtitle = source.map_or_else(
            || {
                dialog.files.names().map_or_else(
                    || tr("Review the import results below").to_owned(),
                    |names| trf("Summary for {}", &[&names]),
                )
            },
            |(browser, _)| trf("Summary for {}", &[browser.label]),
        );
        let failed = dialog.results.failed();
        let none = Categories {
            passwords: false,
            cookies: false,
            history: false,
            extensions: false,
        };
        let again = |selector, failed, only| Self::import_again(selector, failed, only, cx);
        let only = Categories {
            passwords: true,
            ..none
        };
        let passwords = passwords
            .map(|row| row.children(again("import-retry-passwords", failed.passwords, only)));
        let only = Categories {
            cookies: true,
            ..none
        };
        let cookies =
            cookies.map(|row| row.children(again("import-retry-cookies", failed.cookies, only)));
        let only = Categories {
            history: true,
            ..none
        };
        let history =
            history.map(|row| row.children(again("import-retry-history", failed.history, only)));
        let only = Categories {
            extensions: true,
            ..none
        };
        let extensions = extensions
            .map(|row| row.children(again("import-retry-extensions", failed.extensions, only)));
        let rows = [passwords, cookies, history, extensions];
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_color(muted).child(subtitle))
            .child(
                div()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .children(rows.into_iter().flatten()),
            )
            .children(Self::export_notes(dialog, cx))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("import-more", tr("Import more"), false, cx)
                            .debug_selector(|| "import-more".to_owned())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.change_import(
                                    |dialog| {
                                        dialog.results = Results::default();
                                        dialog.files = files::Files::default();
                                        dialog.phase = Phase::Configure;
                                    },
                                    cx,
                                );
                            })),
                    )
                    .child(
                        button("import-done", tr("Done"), true, cx)
                            .debug_selector(|| "import-done".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_browser_import(window, cx);
                            })),
                    ),
            )
    }
}

#[cfg(test)]
impl Workbench {
    /// Import from the browsers under `places`, with the keyring of `bus`.
    pub(in crate::workbench) fn import_from(&mut self, places: Places, bus: Bus) {
        self.browser.imports.places = Some(places);
        self.browser.imports.bus = bus;
    }
}
