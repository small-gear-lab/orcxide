//! "Passwords" under Session & cookies: the saved logins of the profile that is used.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/renderer/src/components/settings/browser/passwords/` and
//! `src/main/ipc/browser/browser-passwords-entry-ipc.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::cell::{Cell, RefCell};
use std::io::Read as _;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use crate::browser::passwords::{Entry, Failure, Summary, Vaults, csv, host_of, key::Keyring};
use crate::browser::profiles::Profile;
use crate::i18n::{tr, trf};
use crate::workbench::browser_import::since;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;

/// Below this many logins every row is on the screen.
const SEARCH_THRESHOLD: usize = 6;
/// How long a copied password stays on the clipboard.
const CLIPBOARD_TIME: Duration = Duration::from_mins(2);

/// What the vault of one profile holds.
type Listed = Result<(Vec<Entry>, Vec<String>), &'static str>;

pub(in crate::workbench) struct State {
    pub(in crate::workbench) vaults: Vaults,
    /// The profile that was asked for, so that it is read once.
    asked: RefCell<Option<String>>,
    /// Which reading is the newest.
    reading: Cell<u64>,
    listed: RefCell<Option<(String, Listed)>>,
    search: Option<(Entity<InputState>, Subscription)>,
    never_open: bool,
    said: Option<String>,
    form: Option<Box<Form>>,
}

impl Default for State {
    fn default() -> Self {
        // Tests must not read the keyring or the files of whoever runs them.
        let directory = orcxide_core::Places::of_user()
            .filter(|_| !cfg!(test))
            .map(|places| places.registry.with_file_name("browser-passwords"));
        Self::of(Vaults::new(directory, Keyring::default()))
    }
}

impl State {
    fn of(vaults: Vaults) -> Self {
        Self {
            vaults,
            asked: RefCell::default(),
            reading: Cell::new(0),
            listed: RefCell::default(),
            search: None,
            never_open: false,
            said: None,
            form: None,
        }
    }

    /// Read the vault again when it is next shown.
    pub(in crate::workbench) fn changed(&self) {
        self.asked.replace(None);
    }
}

/// "Add password" or "Edit password".
struct Form {
    profile: String,
    /// The entry that is edited; a new one without it.
    id: Option<String>,
    site: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    note: Entity<InputState>,
    shown: bool,
    error: Option<&'static str>,
    saving: bool,
}

/// Why a login that was typed is not saved.
const fn refusal(failure: &Failure) -> &'static str {
    match failure {
        Failure::InvalidOrigin => "Enter a website address, like example.com.",
        Failure::InvalidPassword => "Enter a password.",
        Failure::Duplicate => "A password for this username is already saved for this site.",
        Failure::Unavailable(_) | Failure::NotFound => "Could not save this password.",
    }
}

/// The lines that say what came of an import.
pub(in crate::workbench) fn imported(summary: Summary) -> String {
    let count = |one: &'static str, more: &'static str, count: usize| {
        trf(if count == 1 { one } else { more }, &[&count.to_string()])
    };
    let said = count(
        "Imported {} password",
        "Imported {} passwords",
        summary.imported,
    );
    let skipped: Vec<String> = [
        (summary.duplicates, "{} already saved", "{} already saved"),
        (
            summary.conflicts,
            "{} kept because a different password is saved",
            "{} kept because a different password is saved",
        ),
        (summary.invalid, "{} unreadable row", "{} unreadable rows"),
        (
            summary.undecryptable,
            "{} protected by the browser; export a CSV from it instead",
            "{} protected by the browser; export a CSV from it instead",
        ),
    ]
    .into_iter()
    .filter(|(number, ..)| *number > 0)
    .map(|(number, one, more)| count(one, more, number))
    .collect();
    if skipped.is_empty() {
        said
    } else {
        format!("{said} — {}", skipped.join(" · "))
    }
}

fn not_imported(detail: &'static str) -> String {
    format!("{}: {}", tr("Could not import passwords"), tr(detail))
}

/// Read the CSV file and save its logins.
fn import_file(vaults: &Vaults, profile: &str, file: &PathBuf) -> String {
    let mut text = Vec::new();
    let read = std::fs::File::open(file)
        .and_then(|file| file.take(csv::MAX_BYTES + 1).read_to_end(&mut text));
    if read.is_err() {
        return tr("Could not import passwords").to_owned();
    }
    let parsed = String::from_utf8(text)
        .map_err(|_| csv::Refused::Malformed)
        .and_then(|text| csv::parse(&text));
    match parsed {
        Err(refused) => not_imported(refused.said()),
        Ok(read) => match vaults.import(profile, &read.rows) {
            Ok(mut summary) => {
                summary.invalid += read.invalid;
                imported(summary)
            }
            Err(Failure::Unavailable(reason)) => not_imported(reason),
            Err(_) => tr("Could not import passwords").to_owned(),
        },
    }
}

impl Workbench {
    /// Read the vault of `profile` away from the window, once.
    fn read_passwords(&self, profile: &str, cx: &Context<Self>) {
        let state = &self.settings.passwords;
        if state.asked.borrow().as_deref() == Some(profile) {
            return;
        }
        state.asked.replace(Some(profile.to_owned()));
        let reading = state.reading.get() + 1;
        state.reading.set(reading);
        let (vaults, profile) = (state.vaults.clone(), profile.to_owned());
        let of = profile.clone();
        let listed = cx.background_spawn(async move {
            vaults.list(&of).map_err(|failure| match failure {
                Failure::Unavailable(reason) => reason,
                _ => "Saved passwords exist but could not be read.",
            })
        });
        cx.spawn(async move |this, cx| {
            let listed = listed.await;
            let _ = this.update(cx, |this, cx| {
                let state = &this.settings.passwords;
                if state.reading.get() == reading {
                    state.listed.replace(Some((profile, listed)));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Run `work` on the vaults away from the window, say what it returns and read the list again.
    fn change_passwords(
        &mut self,
        work: impl FnOnce(&Vaults) -> Option<String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let vaults = self.settings.passwords.vaults.clone();
        self.settings.passwords.said = None;
        let done = cx.background_spawn(async move { work(&vaults) });
        cx.spawn(async move |this, cx| {
            let said = done.await;
            let _ = this.update(cx, |this, cx| {
                this.settings.passwords.said = said;
                this.settings.passwords.changed();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// "Import": from a CSV file, or from another browser.
    fn password_import_button(profile: &Profile, ready: bool, cx: &Context<Self>) -> Div {
        let import = Button::new("passwords-import")
            .debug_selector(|| "passwords-import".to_owned())
            .outline()
            .small()
            .label(tr("Import"))
            .dropdown_caret(true)
            .disabled(!ready);
        let (workbench, into) = (cx.weak_entity(), profile.clone());
        div().child(import.dropdown_menu(move |menu, _, _| {
            let (file, browser) = (workbench.clone(), workbench.clone());
            let (id, into) = (into.id.clone(), into.clone());
            menu.item(
                PopupMenuItem::new(tr("From a CSV file…")).on_click(move |_, window, cx| {
                    let _ = file.update(cx, |_, cx| {
                        Self::pick_password_file(id.clone(), window, cx);
                    });
                }),
            )
            .item(
                PopupMenuItem::new(tr("From another browser…")).on_click(move |_, window, cx| {
                    let _ = browser.update(cx, |this, cx| {
                        this.open_password_import(into.clone(), window, cx);
                    });
                }),
            )
        }))
    }

    pub(super) fn password_card(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let profile = self.used_profile()?;
        self.read_passwords(&profile.id, cx);
        let state = &self.settings.passwords;
        let listed = state.listed.borrow().clone();
        let listed = listed
            .filter(|(of, _)| *of == profile.id)
            .map(|(_, listed)| listed);
        let muted = cx.theme().muted_foreground;
        let ready = matches!(listed, Some(Ok(_)));
        let import = Self::password_import_button(&profile, ready, cx);
        let id = profile.id.clone();
        let add = button("passwords-add", tr("Add"), false, cx)
            .debug_selector(|| "passwords-add".to_owned())
            .when(!ready, |add| add.opacity(0.5))
            .when(ready, |add| {
                add.on_click(cx.listener(move |this, _, window, cx| {
                    this.open_password_form(id.clone(), None, window, cx);
                }))
            });
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("Passwords")),
                    )
                    .child(div().text_color(muted).child(trf(
                        "Orcxide fills a {} login only when you select it under a sign-in field.",
                        &[&profile.label],
                    ))),
            )
            .child(div().flex().gap_2().child(import).child(add));
        let unavailable = match &listed {
            Some(Err(reason)) => Some(
                div()
                    .debug_selector(|| "passwords-off".to_owned())
                    .px_3()
                    .py_2()
                    .border_1()
                    .border_color(cx.theme().danger)
                    .rounded(cx.theme().radius)
                    .child(tr("Saved passwords are off on this computer"))
                    .child(div().text_color(muted).child(tr(reason))),
            ),
            _ => None,
        };
        let body = match listed {
            Some(Ok((entries, never))) => Some(self.password_list(&profile, &entries, never, cx)),
            _ => None,
        };
        Some(
            div()
                .debug_selector(|| "passwords".to_owned())
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .child(head)
                .children(unavailable)
                .children(state.said.clone().map(|said| {
                    div()
                        .debug_selector(|| "passwords-said".to_owned())
                        .child(said)
                }))
                .child(self.password_switches(cx))
                .children(body)
                .into_any_element(),
        )
    }

    fn password_switches(&self, cx: &Context<Self>) -> Div {
        let on = self
            .browser_config()
            .is_ok_and(|config| config.passwords_offer_to_save.unwrap_or(true));
        let muted = cx.theme().muted_foreground;
        let row = |title: &'static str, said: &'static str, switch: Div| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(title))
                        .child(div().text_color(muted).child(said)),
                )
                .child(switch)
        };
        let offer = div().debug_selector(|| "passwords-offer".to_owned()).child(
            Switch::new("passwords-offer")
                .checked(on)
                .small()
                .on_click(cx.listener(|this, checked: &bool, window, cx| {
                    let value = toml_edit::Value::from(*checked);
                    this.put_setting("browser.passwords_offer_to_save", Some(value), window, cx);
                })),
        );
        // Linux has no Touch ID: the switch of Orca stands there, off.
        let reauth = div().child(
            Switch::new("passwords-reauth")
                .checked(false)
                .small()
                .disabled(true),
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(row(
                tr("Offer to save passwords"),
                tr("After you sign in to a site in Orcxide’s browser, offer to save the login."),
                offer,
            ))
            .child(row(
                tr("Ask for Touch ID before filling"),
                tr("This computer can’t confirm it’s you with Touch ID, so passwords show and fill without a check."),
                reauth,
            ))
    }

    fn password_list(
        &self,
        profile: &crate::browser::profiles::Profile,
        entries: &[Entry],
        never: Vec<String>,
        cx: &Context<Self>,
    ) -> Div {
        let state = &self.settings.passwords;
        let muted = cx.theme().muted_foreground;
        let needle = state
            .search
            .as_ref()
            .map_or_else(String::new, |(input, _)| {
                input.read(cx).value().trim().to_lowercase()
            });
        let searched = entries.len() > SEARCH_THRESHOLD;
        let mut shown: Vec<&Entry> = entries
            .iter()
            .filter(|entry| {
                !searched
                    || entry.origin.to_lowercase().contains(&needle)
                    || entry.username.to_lowercase().contains(&needle)
            })
            .collect();
        shown.sort_by(|a, b| {
            (host_of(&a.origin), &a.origin, &a.username).cmp(&(
                host_of(&b.origin),
                &b.origin,
                &b.username,
            ))
        });
        let empty = entries.is_empty().then(|| {
            div()
                .debug_selector(|| "passwords-empty".to_owned())
                .flex()
                .flex_col()
                .items_center()
                .py_4()
                .child(tr("No saved passwords yet"))
                .child(div().text_color(muted).child(tr(
                    "Save logins after signing in or import them from a browser or CSV file.",
                )))
        });
        let search = state
            .search
            .as_ref()
            .filter(|_| searched)
            .map(|(input, _)| Input::new(input));
        let none = (!entries.is_empty() && shown.is_empty()).then(|| {
            div()
                .text_color(muted)
                .child(tr("No saved passwords match."))
        });
        let mut rows = Vec::new();
        for (at, entry) in shown.iter().enumerate() {
            if at == 0 || shown[at - 1].origin != entry.origin {
                rows.push(Self::password_site(&entry.origin, &shown, muted));
            }
            rows.push(Self::password_row(at, &profile.id, entry, cx));
        }
        let never = (!never.is_empty()).then(|| self.never_list(&profile.id, never, cx));
        let delete = {
            let (id, label) = (profile.id.clone(), profile.label.clone());
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .pt_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(tr("Delete all password data")),
                        )
                        .child(div().text_color(muted).child(trf(
                            "Every saved password, note and never-save site in the {} profile.",
                            &[&profile.label],
                        ))),
                )
                .child(
                    button("passwords-delete-all", tr("Delete…"), false, cx)
                        .debug_selector(|| "passwords-delete-all".to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm_passwords_deletion(id.clone(), &label, window, cx);
                        })),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(empty)
            .children(search)
            .children(none)
            .children(rows)
            .children(never)
            .child(delete)
    }

    /// The site that the rows under it are of.
    fn password_site(origin: &str, shown: &[&Entry], muted: Hsla) -> Div {
        let count = shown.iter().filter(|entry| entry.origin == origin).count();
        let insecure = if origin.starts_with("http:") {
            " · http"
        } else {
            ""
        };
        let accounts = (count > 1).then(|| {
            div()
                .text_color(muted)
                .child(trf("{} accounts", &[&count.to_string()]))
        });
        div()
            .flex()
            .items_center()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("{}{insecure}", host_of(origin))),
            )
            .children(accounts)
    }

    fn password_row(at: usize, profile: &str, entry: &Entry, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let name = if entry.username.is_empty() {
            tr("(no username)").to_owned()
        } else {
            entry.username.clone()
        };
        let used = entry.last_used_at.map(|used| {
            let when = since((jiff::Timestamp::now().as_millisecond() - used) / 1000);
            div().text_color(muted).child(trf("Used {}", &[&when]))
        });
        let small = |name: &'static str, label: &'static str, cx: &Context<Self>| {
            button((name, at), label, false, cx).debug_selector(move || format!("{name}-{at}"))
        };
        let (copied, edited, removed) = (
            (profile.to_owned(), entry.id.clone()),
            (profile.to_owned(), entry.clone()),
            (profile.to_owned(), entry.clone()),
        );
        div()
            .debug_selector(move || format!("password-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .pl_3()
            .child(div().flex_1().min_w_0().truncate().child(name))
            .children(used)
            .child(small("password-copy", tr("Copy password"), cx).on_click(
                cx.listener(move |this, _, _, cx| this.copy_password(copied.clone(), cx)),
            ))
            .child(small("password-edit", tr("Edit"), cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    let (profile, entry) = edited.clone();
                    this.open_password_form(profile, Some(entry), window, cx);
                },
            )))
            .child(
                small("password-delete", tr("Delete…"), cx).on_click(cx.listener(
                    move |this, _, window, cx| {
                        let (profile, entry) = removed.clone();
                        this.confirm_password_deletion(profile, &entry, window, cx);
                    },
                )),
            )
    }

    fn never_list(&self, profile: &str, never: Vec<String>, cx: &Context<Self>) -> Div {
        let open = self.settings.passwords.never_open;
        let title = if never.len() == 1 {
            trf("Never saved for {} site", &["1"])
        } else {
            trf("Never saved for {} sites", &[&never.len().to_string()])
        };
        let rows = never.into_iter().enumerate().filter(|_| open);
        let rows = rows.map(|(at, origin)| {
            let profile = profile.to_owned();
            let host = host_of(&origin).to_owned();
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .pl_3()
                .child(div().flex_1().min_w_0().truncate().child(host))
                .child(
                    button(("never-remove", at), tr("Remove"), false, cx)
                        .debug_selector(move || format!("never-remove-{at}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let (profile, origin) = (profile.clone(), origin.clone());
                            this.change_passwords(
                                move |vaults| {
                                    // What is left says whether it went.
                                    let _ = vaults.remove_never(&profile, &origin);
                                    None
                                },
                                cx,
                            );
                        })),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .id("never-title")
                    .debug_selector(|| "never-title".to_owned())
                    .cursor_pointer()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{} {title}", if open { "▾" } else { "▸" }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let state = &mut this.settings.passwords;
                        state.never_open = !state.never_open;
                        cx.notify();
                    })),
            )
            .children(rows)
    }

    fn copy_password(&self, (profile, id): (String, String), cx: &Context<Self>) {
        let vaults = self.settings.passwords.vaults.clone();
        let password = cx.background_spawn(async move { vaults.password(&profile, &id) });
        cx.spawn(async move |this, cx| {
            let Ok(password) = password.await else {
                return;
            };
            let copied = this.update(cx, |this, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(password.clone()));
                this.settings.passwords.said = Some(
                    tr("Password copied. Orcxide clears it from the clipboard in 2 minutes.")
                        .to_owned(),
                );
                cx.notify();
            });
            if copied.is_err() {
                return;
            }
            cx.background_executor().timer(CLIPBOARD_TIME).await;
            let _ = this.update(cx, |_, cx| {
                let held = cx.read_from_clipboard().and_then(|item| item.text());
                if held.as_deref() == Some(password.as_str()) {
                    cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
                }
            });
        })
        .detach();
    }

    fn confirm_password_deletion(
        &mut self,
        profile: String,
        entry: &Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = if entry.username.is_empty() {
            tr("(no username)").to_owned()
        } else {
            entry.username.clone()
        };
        let lines = vec![
            Line::Text(host_of(&entry.origin).to_owned()),
            Line::Text(name),
            Line::Warning(tr("Orcxide won’t fill it anymore. This can’t be undone.").to_owned()),
        ];
        let id = entry.id.clone();
        let delete = Choice::new(
            "password-delete-confirm",
            "Delete",
            true,
            move |this, _, cx| {
                let (profile, id) = (profile.clone(), id.clone());
                this.change_passwords(
                    move |vaults| {
                        let _ = vaults.remove(&profile, &id);
                        None
                    },
                    cx,
                );
            },
        );
        let ticket = self.next_id();
        let asked = Confirmation::new(tr("Delete").to_owned(), lines, vec![delete], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn confirm_passwords_deletion(
        &mut self,
        profile: String,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = vec![Line::Warning(trf(
            "All saved passwords, notes, and never-save sites in the {} profile will be permanently deleted. This can’t be undone.",
            &[label],
        ))];
        let delete = Choice::new(
            "passwords-delete-all-confirm",
            "Delete",
            true,
            move |this, _, cx| {
                let profile = profile.clone();
                this.change_passwords(
                    move |vaults| {
                        Some(
                            match vaults.delete(&profile) {
                                Ok(()) => tr("Password data deleted"),
                                Err(_) => tr("Could not delete password data"),
                            }
                            .to_owned(),
                        )
                    },
                    cx,
                );
            },
        );
        let ticket = self.next_id();
        let asked = Confirmation::new(tr("Delete").to_owned(), lines, vec![delete], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn pick_password_file(profile: String, window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(file) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.import_password_file(profile, file, cx));
        })
        .detach();
    }

    pub(in crate::workbench) fn import_password_file(
        &mut self,
        profile: String,
        file: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.change_passwords(move |vaults| Some(import_file(vaults, &profile, &file)), cx);
    }

    /// Open "Add password", or "Edit password" of `entry` with what is saved.
    fn open_password_form(
        &self,
        profile: String,
        entry: Option<Entry>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let vaults = self.settings.passwords.vaults.clone();
        let of = entry
            .as_ref()
            .map(|entry| (profile.clone(), entry.id.clone()));
        let saved = cx.background_spawn(async move {
            of.map_or_else(
                || Ok(Default::default()),
                |(profile, id)| {
                    let password = vaults.password(&profile, &id)?;
                    Ok::<_, Failure>((password, vaults.note(&profile, &id)?))
                },
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let saved: Result<(String, String), Failure> = saved.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Ok((password, note)) = saved else {
                    this.settings.passwords.changed();
                    return cx.notify();
                };
                this.show_password_form(profile, entry, password, note, window, cx);
            });
        })
        .detach();
    }

    fn show_password_form(
        &mut self,
        profile: String,
        entry: Option<Entry>,
        password: String,
        note: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut line = |placeholder: &'static str, value: String, masked: bool| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(tr(placeholder))
                    .masked(masked)
                    .default_value(value)
            })
        };
        let (site, username, id) = entry.map_or_else(Default::default, |entry| {
            (
                host_of(&entry.origin).to_owned(),
                entry.username,
                Some(entry.id),
            )
        });
        let form = Form {
            profile,
            site: line("example.com", site, false),
            username: line("Email or username", username, false),
            password: line("Password", password, true),
            note: line("Note", note, false),
            id,
            shown: false,
            error: None,
            saving: false,
        };
        let first = if form.id.is_some() {
            &form.username
        } else {
            &form.site
        };
        first.update(cx, |input, cx| input.focus(window, cx));
        self.settings.passwords.form = Some(Box::new(form));
        cx.notify();
    }

    fn close_password_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.passwords.form = None;
        self.focus_settings(window, cx);
        cx.notify();
    }

    fn save_password_form(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.settings.passwords.form else {
            return;
        };
        if form.saving {
            return;
        }
        form.saving = true;
        form.error = None;
        let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let (profile, id) = (form.profile.clone(), form.id.clone());
        let (site, username) = (value(&form.site), value(&form.username).trim().to_owned());
        let (password, note) = (value(&form.password), value(&form.note));
        let vaults = self.settings.passwords.vaults.clone();
        let done = cx.background_spawn(async move {
            id.map_or_else(
                || vaults.create(&profile, &site, &username, &password, &note),
                |id| vaults.change(&profile, &id, Some(&username), Some(&password), Some(&note)),
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let state = &mut this.settings.passwords;
                match done {
                    Ok(()) => {
                        state.changed();
                        this.close_password_form(window, cx);
                    }
                    Err(failure) => {
                        if let Some(form) = &mut state.form {
                            form.error = Some(refusal(&failure));
                            form.saving = false;
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The dialog of a login, and its title.
    pub(in crate::workbench) fn password_form_view(
        &self,
        cx: &Context<Self>,
    ) -> Option<(&'static str, AnyElement)> {
        let form = self.settings.passwords.form.as_deref()?;
        let muted = cx.theme().muted_foreground;
        let editing = form.id.is_some();
        let title = if editing {
            tr("Edit password")
        } else {
            tr("Add password")
        };
        let field = |name: &'static str, label: &'static str, input: Input| {
            div()
                .child(label)
                .child(div().debug_selector(move || name.to_owned()).child(input))
        };
        let toggle = div()
            .id("password-show")
            .debug_selector(|| "password-show".to_owned())
            .cursor_pointer()
            .text_color(muted)
            .child(if form.shown {
                tr("Hide password")
            } else {
                tr("Show password")
            })
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(form) = &mut this.settings.passwords.form {
                    form.shown = !form.shown;
                    let masked = !form.shown;
                    form.password.update(cx, |input, cx| {
                        input.set_masked(masked, window, cx);
                    });
                    cx.notify();
                }
            }));
        let buttons = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                button("password-cancel", tr("Cancel"), false, cx)
                    .debug_selector(|| "password-cancel".to_owned())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.close_password_form(window, cx)),
                    ),
            )
            .child(
                button("password-save", tr("Save"), true, cx)
                    .debug_selector(|| "password-save".to_owned())
                    .when(form.saving, |save| save.opacity(0.5))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.save_password_form(window, cx)),
                    ),
            );
        let content = div()
            .debug_selector(|| "password-form".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.close_password_form(window, cx),
                    "enter" => this.save_password_form(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(div().text_color(muted).child(tr(
                "Orcxide fills it when you pick it under a sign-in field on this site.",
            )))
            .child(field(
                "password-site",
                tr("Site"),
                Input::new(&form.site).disabled(editing),
            ))
            .child(field(
                "password-username",
                tr("Username"),
                Input::new(&form.username),
            ))
            .child(
                field("password-value", tr("Password"), Input::new(&form.password)).child(toggle),
            )
            .child(
                div()
                    .text_color(muted)
                    .child(tr("Save the password you use on this site today.")),
            )
            .child(field(
                "password-note",
                tr("Add a note"),
                Input::new(&form.note),
            ))
            .children(form.error.map(|error| {
                div()
                    .debug_selector(|| "password-error".to_owned())
                    .text_color(cx.theme().danger)
                    .child(tr(error))
            }))
            .child(buttons);
        Some((title, content.into_any_element()))
    }

    /// Whether what is sought in the settings finds the passwords, by Orca's words for them.
    pub(super) fn passwords_sought(sought: &str) -> bool {
        const WORDS: [&str; 6] = [
            "Passwords",
            "Saved logins for Orcxide’s browser: add, import, edit and delete them.",
            "browser",
            "Offer to save passwords",
            "Ask for Touch ID before filling",
            "autofill",
        ];
        let found = |said: &str| said.to_lowercase().contains(sought);
        WORDS.iter().any(|word| found(tr(word)))
            || ["logins", "import", "csv", "vault", "touch id"]
                .iter()
                .any(|word| found(word))
    }

    /// The search box of the list, made with the other fields of the page.
    pub(super) fn password_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search passwords")));
        let typed = cx.subscribe(&input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let state = &mut self.settings.passwords;
        state.search = Some((input, typed));
        state.said = None;
        state.form = None;
        state.changed();
    }
}

#[cfg(test)]
impl Workbench {
    pub(in crate::workbench) fn passwords_in(&mut self, vaults: Vaults) {
        self.settings.passwords = State::of(vaults);
    }
}

#[cfg(test)]
mod tests {
    use super::{Summary, imported};

    #[test]
    fn what_came_of_an_import_is_said() {
        assert_eq!(
            imported(Summary {
                imported: 1,
                ..Summary::default()
            }),
            "Imported 1 password"
        );
        assert_eq!(
            imported(Summary {
                imported: 2,
                duplicates: 1,
                invalid: 2,
                ..Summary::default()
            }),
            "Imported 2 passwords — 1 already saved · 2 unreadable rows"
        );
    }
}
