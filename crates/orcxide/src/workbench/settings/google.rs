// Settings › Bots › Google: the team's app on this computer, the accounts signed in and their services. Ported from
// Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/bots/google/GoogleAccountSettings.tsx
//   src/renderer/src/components/bots/google/GoogleAccountRow.tsx
//   src/renderer/src/components/bots/google/GoogleServicePicker.tsx
//   src/renderer/src/components/bots/google/GoogleSignInWaiting.tsx
//   src/renderer/src/components/bots/google/GoogleAddServiceDialog.tsx
//   src/renderer/src/components/bots/google/google-account-readiness.ts
//   src/renderer/src/components/bots/google/google-connect-client.ts
//   src/renderer/src/components/bots/google/google-copy.ts
//   src/shared/google/google-console-setup.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::cell::Cell;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use orcxide_core::Bot;

use super::Workbench;
use crate::google::Host;
use crate::google::readiness::{Readiness, State};
use crate::google::scopes::{Choice, Service};
use crate::google::store::{Account, Client};
use crate::i18n::{tr, trf};
use crate::workbench::Overlay;
use crate::workbench::confirm::{self, Confirmation, Line};

/// As large as a file of a Google app may be.
const CLIENT_BYTES: u64 = 64 * 1024;

/// What is kept of Google on this computer.
#[derive(Debug, Clone)]
struct View {
    client: Option<Client>,
    accounts: Vec<Account>,
    default: Option<String>,
    /// The bots that have Google on, by their folders.
    bots: Vec<String>,
}

/// A sign-in that waits for Google's page.
struct Waiting {
    /// The page to open again; not there until the sign-in was started.
    page: Option<String>,
    /// The address that was pasted back goes here.
    pasted: Sender<String>,
    field: Entity<InputState>,
    cancelled: Arc<AtomicBool>,
    /// Why what was pasted is not taken.
    refused: Option<String>,
    number: u64,
    _entered: Subscription,
}

/// What a sign-in tells the window.
enum Told {
    Page(String),
    Refused(String),
    Done(Result<Box<Account>, String>),
}

#[derive(Default)]
pub(in crate::workbench) struct Page {
    /// Google as it is for a test; that of the user else.
    pub(in crate::workbench) host: Option<Host>,
    view: Option<Result<View, String>>,
    /// Whether it was read, or is being read.
    asked: Cell<bool>,
    /// The services of the first sign-in.
    picked: Option<Vec<Choice>>,
    waiting: Option<Waiting>,
    failed: Option<String>,
    said: Option<String>,
    /// The account that a service is being added to, and the services picked for it.
    adding: Option<(String, Vec<Choice>)>,
    signed: u64,
}

impl Page {
    /// Read it again when it is next shown.
    pub(in crate::workbench) fn changed(&self) {
        self.asked.set(false);
    }

    /// Pick services to add to the account `email`.
    pub(in crate::workbench) fn add_service(&mut self, email: String) {
        self.adding = Some((email, Vec::new()));
    }

    pub(in crate::workbench) fn host(&self) -> Result<Host, String> {
        match &self.host {
            Some(host) => Ok(host.clone()),
            // Tests must not read the keyring or the files of whoever runs them.
            None if cfg!(test) => Err("there is no home directory".to_owned()),
            None => Host::of_user(),
        }
    }
}

fn read(host: &Host) -> Result<View, String> {
    Ok(View {
        client: host.store.client()?,
        accounts: host.store.accounts()?,
        default: host.store.default_account()?,
        bots: host.store.bots()?.into_keys().collect(),
    })
}

fn choice_label(choice: Choice) -> &'static str {
    match choice {
        Choice::Gmail => "Gmail",
        Choice::Calendar => tr("Calendar"),
        Choice::Files => tr("Drive, Docs and Sheets"),
    }
}

fn choice_description(choice: Choice) -> &'static str {
    match choice {
        Choice::Gmail => tr("Search and read mail, write drafts, send when you say so"),
        Choice::Calendar => tr("See, create and move events"),
        Choice::Files => tr("Find, read and edit files"),
    }
}

fn service_label(service: Service) -> &'static str {
    match service {
        Service::Contacts => tr("Find people by name"),
        Service::Calendar => tr("Calendar"),
        Service::Drive => tr("Drive"),
        other => other.label(),
    }
}

/// The first thing that an account still needs: Drive stands for Docs and Sheets, as they are picked together.
fn problem(account: &Account) -> Option<(&'static str, &Readiness)> {
    let found = account.services.iter().find(|r| r.state != State::Ready)?;
    let label = match found.service {
        Service::Drive | Service::Docs | Service::Sheets => choice_label(Choice::Files),
        service => service_label(service),
    };
    Some((label, found))
}

fn problem_line(label: &str, state: State) -> String {
    let said = match state {
        State::NeedsPermission => "{} not allowed",
        State::ApiDisabled => "{} turned off in Google Cloud",
        State::BlockedByAdmin => "{} blocked by your admin",
        State::Ready | State::Error => "{} couldn’t be checked",
    };
    trf(said, &[label])
}

/// What the account has of the services that a person picks.
fn choices_of(account: &Account) -> Vec<Choice> {
    let has = |choice: Choice| {
        account.services.iter().any(|r| match choice {
            Choice::Gmail => r.service == Service::Gmail,
            Choice::Calendar => r.service == Service::Calendar,
            Choice::Files => matches!(r.service, Service::Drive | Service::Docs | Service::Sheets),
        })
    };
    Choice::ALL
        .into_iter()
        .filter(|&choice| has(choice))
        .collect()
}

/// What a sign-in asks Google for: what the account has, else every service.
fn sign_in_choices(account: Option<&Account>) -> Vec<Choice> {
    let choices = account.map_or_default(choices_of);
    if choices.is_empty() {
        Choice::ALL.to_vec()
    } else {
        choices
    }
}

/// The name of the file that is given to teammates.
fn file_name(project: Option<&str>) -> String {
    format!("{}-google-app.orca.json", project.unwrap_or("team"))
}

/// A button that a test can find.
fn marked(name: &'static str, button: Button) -> Div {
    div().debug_selector(move || name.to_owned()).child(button)
}

fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

impl Workbench {
    fn read_google(&self, cx: &Context<Self>) {
        let host = self.settings.google.host();
        let reading = cx.background_spawn(async move { host.and_then(|host| read(&host)) });
        cx.spawn(async move |this, cx| {
            let view = reading.await;
            // Fails only when the window is gone.
            let _ = this.update(cx, |this, cx| {
                this.settings.google.view = Some(view);
                cx.notify();
            });
        })
        .detach();
    }

    /// Do `work` on Google aside, say what came of it and read it all again.
    fn google_work(
        &self,
        work: impl FnOnce(&Host) -> Result<Option<String>, String> + Send + 'static,
        cx: &Context<Self>,
    ) {
        let host = self.settings.google.host();
        let done = cx.background_spawn(async move { host.and_then(|host| work(&host)) });
        cx.spawn(async move |this, cx| {
            let said = done.await.unwrap_or_else(Some);
            let _ = this.update(cx, |this, cx| {
                this.settings.google.said = said;
                this.settings.google.changed();
                cx.notify();
            });
        })
        .detach();
    }

    /// Start a sign-in for `choices`, as `account` when one is named: its page opens in the browser.
    fn google_sign_in(
        &mut self,
        account: Option<String>,
        choices: Vec<Choice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = match self.settings.google.host() {
            Ok(host) => host,
            Err(why) => {
                self.settings.google.failed = Some(why);
                cx.notify();
                return;
            }
        };
        let (pasted, taken) = std::sync::mpsc::channel();
        let (tell, told) = async_channel::unbounded();
        let cancelled = Arc::new(AtomicBool::new(false));
        let field = cx.new(|cx| InputState::new(window, cx));
        let entered = cx.subscribe_in(&field, window, |this, field, event, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && let Some(waiting) = &mut this.settings.google.waiting
            {
                waiting.refused = None;
                // The sign-in may be over already.
                let _ = waiting.pasted.send(field.read(cx).value().to_string());
            }
        });
        self.settings.google.signed += 1;
        let number = self.settings.google.signed;
        self.settings.google.failed = None;
        self.settings.google.said = None;
        self.settings.google.adding = None;
        self.settings.google.waiting = Some(Waiting {
            page: None,
            pasted,
            field,
            cancelled: cancelled.clone(),
            refused: None,
            number,
            _entered: entered,
        });
        // It waits for a person, so it has a thread of its own.
        std::thread::spawn(move || {
            let done = host
                .sign_in(account.as_deref(), Some(&choices))
                .and_then(|mut signing| {
                    signing.cancelled = cancelled;
                    // Nobody is left to tell when the window is gone.
                    let _ = tell.send_blocking(Told::Page(signing.page.clone()));
                    signing.finish(&taken, &mut |why| {
                        let _ = tell.send_blocking(Told::Refused(why.to_owned()));
                    })
                });
            let _ = tell.send_blocking(Told::Done(done.map(Box::new)));
        });
        cx.spawn(async move |this, cx| {
            while let Ok(told) = told.recv().await {
                let heard = this.update(cx, |this, cx| this.google_told(number, told, cx));
                if heard.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn google_told(&mut self, number: u64, told: Told, cx: &mut Context<Self>) {
        let page = &mut self.settings.google;
        // A sign-in that was cancelled, or gave way to another, says nothing more.
        let Some(waiting) = page.waiting.as_mut().filter(|w| w.number == number) else {
            if matches!(told, Told::Done(Ok(_))) {
                page.changed();
                cx.notify();
            }
            return;
        };
        match told {
            Told::Page(address) => {
                if !cfg!(test) {
                    cx.open_url(&address);
                }
                waiting.page = Some(address);
            }
            Told::Refused(why) => waiting.refused = Some(why),
            Told::Done(done) => {
                page.waiting = None;
                page.failed = done.err();
                page.changed();
            }
        }
        cx.notify();
    }

    fn cancel_google_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(waiting) = self.settings.google.waiting.take() {
            waiting.cancelled.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    /// Take the file of a Google app.
    pub(in crate::workbench) fn import_google_file(&self, file: PathBuf, cx: &Context<Self>) {
        self.google_work(
            move |host| {
                let size = fs::metadata(&file)
                    .map_err(|error| error.to_string())?
                    .len();
                if size > CLIENT_BYTES {
                    return Err(tr("This file is too large to be a Google app file.").to_owned());
                }
                let text = fs::read_to_string(&file).map_err(|error| error.to_string())?;
                host.import_client(&text)?;
                Ok(None)
            },
            cx,
        );
    }

    fn pick_google_file(window: &Window, cx: &Context<Self>) {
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
            let _ = this.update(cx, |this, cx| this.import_google_file(file, cx));
        })
        .detach();
    }

    /// Save the team's app where the person picks. The dialog has asked before it names a file that is there.
    pub(in crate::workbench) fn share_google_app(
        client: &Client,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let directory = std::env::var_os("HOME").map_or_else(PathBuf::new, PathBuf::from);
        let name = file_name(client.project_id.as_deref());
        let picked = cx.prompt_for_new_path(&directory, Some(&name));
        let text = crate::google::client_file::write(client);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(file))) = picked.await else {
                return;
            };
            let said = match save(&file, &text) {
                Ok(()) => tr("Saved. Send the file to your teammates."),
                Err(_) => tr("Couldn’t save the file. Try again."),
            };
            let _ = this.update(cx, |this, cx| {
                this.settings.google.said = Some(said.to_owned());
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_google_disconnect(
        &mut self,
        email: String,
        revoke: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Ok(view)) = &self.settings.google.view else {
            return;
        };
        let next = view.accounts.iter().find(|one| one.email != email);
        let promoted = next
            .filter(|_| view.default.as_deref() == Some(email.as_str()))
            .map(|next| trf("{} becomes the default.", &[&next.email]));
        let note = if revoke {
            "Bots stop using this account here, and Google cancels orcxide’s access everywhere it was allowed."
        } else if view.accounts.len() > 1 {
            "Bots stop using this account here."
        } else {
            "Bots stop using this account here. Bot settings stay, so Connect Google turns it back on."
        };
        let mut lines = vec![Line::Warning(tr(note).to_owned())];
        lines.extend(promoted.map(Line::Text));
        let title = trf("Disconnect {}?", &[&email]);
        let disconnect = confirm::Choice::new(
            "google-disconnect-confirm",
            "Disconnect",
            true,
            move |this, _, cx| {
                let email = email.clone();
                this.google_work(
                    move |host| host.disconnect(&email, revoke).map(|_| None),
                    cx,
                );
            },
        );
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![disconnect], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// The boxes of the services, of which `picked` are ticked.
    fn google_services(
        offered: &[Choice],
        picked: &[Choice],
        toggle: impl Fn(&mut Self, Choice, bool) + Clone + 'static,
        cx: &Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(offered.iter().map(|&choice| {
                let toggle = toggle.clone();
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        Checkbox::new(SharedString::from(format!("google-{}", choice.name())))
                            .checked(picked.contains(&choice))
                            .on_click(cx.listener(move |this, ticked: &bool, _, cx| {
                                toggle(this, choice, *ticked);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .child(choice_label(choice))
                            .child(muted(choice_description(choice), cx)),
                    )
            }))
    }

    /// What is shown while Google's page waits.
    fn google_waiting(waiting: &Waiting, cx: &Context<Self>) -> Div {
        let again = waiting.page.clone();
        div()
            .debug_selector(|| "google-waiting".to_owned())
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(tr("Finish connecting Google in your browser."))
            .child(muted(tr("Pick your account and click Allow."), cx))
            .children(again.map(|page| {
                marked(
                    "google-open-again",
                    Button::new("google-open-again")
                        .link()
                        .xsmall()
                        .icon(IconName::ExternalLink)
                        .label(tr("Open again"))
                        .on_click(move |_, _, cx| cx.open_url(&page)),
                )
            }))
            .child(muted(
                tr("After you click Allow, the page won’t load. Paste its address here."),
                cx,
            ))
            .child(div().w_full().child(Input::new(&waiting.field).small()))
            .children(
                waiting
                    .refused
                    .clone()
                    .map(|why| div().text_xs().text_color(cx.theme().danger).child(why)),
            )
            .child(marked(
                "google-cancel",
                Button::new("google-cancel")
                    .outline()
                    .small()
                    .label(tr("Cancel"))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_google_sign_in(cx))),
            ))
    }

    fn google_account_row(
        number: usize,
        account: &Account,
        default: bool,
        cx: &Context<Self>,
    ) -> Div {
        let email = account.email.clone();
        let connected = account.ended.is_none();
        let problem = connected.then(|| problem(account)).flatten();
        let line = if let Some((label, found)) = &problem {
            problem_line(label, found.state)
        } else if connected {
            [Service::Gmail, Service::Calendar, Service::Drive]
                .into_iter()
                .filter(|&service| {
                    account
                        .services
                        .iter()
                        .any(|r| r.service == service && r.state == State::Ready)
                })
                .map(service_label)
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            tr("Signed out by Google").to_owned()
        };
        let words = account
            .ended
            .as_ref()
            .and_then(|ended| ended.google.clone());
        let attention = !connected || problem.is_some();
        let fix = Self::google_fix(number, account, problem.map(|(_, found)| found), cx);
        let other = email.clone();
        let menu = Self::google_menu(number, &email, connected, cx);
        div()
            .debug_selector(move || format!("google-account-{number}"))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .py_1()
            .child(
                div()
                    .flex_1()
                    .min_w_40()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .font_weight(FontWeight::MEDIUM)
                            .child(div().min_w_0().truncate().child(email))
                            .children(default.then(|| {
                                div()
                                    .px_1p5()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .text_xs()
                                    .child(tr("Default"))
                            })),
                    )
                    .child(
                        muted(line, cx).when(attention, |line| line.text_color(cx.theme().warning)),
                    )
                    .children(words.map(|words| muted(words, cx))),
            )
            .children(fix)
            .children((!default).then(|| {
                Button::new(("google-default", number))
                    .outline()
                    .small()
                    .label(tr("Set as default"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let email = other.clone();
                        this.google_work(
                            move |host| host.store.set_default(&email).map(|_| None),
                            cx,
                        );
                    }))
            }))
            .child(menu)
    }

    /// What can be done with an account besides what mends it.
    fn google_menu(
        number: usize,
        email: &str,
        connected: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let email = email.to_owned();
        let workbench = cx.weak_entity();
        Button::new(("google-actions", number))
            .ghost()
            .small()
            .icon(IconName::Ellipsis)
            .tooltip(trf("{} actions", &[&email]))
            .dropdown_menu({
                let email = email.clone();
                move |mut menu, _, _| {
                    let entry = |label: &'static str, run: Run| {
                        let workbench = workbench.clone();
                        PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| run(this, window, cx));
                        })
                    };
                    if connected {
                        let email = email.clone();
                        menu = menu
                            .item(entry(
                                "Add a service…",
                                Box::new(move |this, _, cx| {
                                    this.settings.google.adding = Some((email.clone(), Vec::new()));
                                    cx.notify();
                                }),
                            ))
                            .separator();
                    }
                    for (label, revoke) in [
                        ("Remove from this computer", false),
                        ("Remove and revoke at Google", true),
                    ] {
                        let email = email.clone();
                        menu = menu.item(entry(
                            label,
                            Box::new(move |this, window, cx| {
                                this.confirm_google_disconnect(email.clone(), revoke, window, cx);
                            }),
                        ));
                    }
                    menu
                }
            })
    }

    /// The one thing that mends an account.
    fn google_fix(
        number: usize,
        account: &Account,
        found: Option<&Readiness>,
        cx: &Context<Self>,
    ) -> Option<Button> {
        let button = |label: &'static str| {
            Button::new(("google-fix", number))
                .outline()
                .small()
                .label(tr(label))
        };
        let email = account.email.clone();
        let choices = sign_in_choices(Some(account));
        let again = cx.listener(move |this: &mut Self, _, window, cx| {
            this.google_sign_in(Some(email.clone()), choices.clone(), window, cx);
        });
        if account.ended.is_some() {
            return Some(button("Reconnect").primary().on_click(again));
        }
        let found = found?;
        Some(match found.state {
            State::Ready => return None,
            State::NeedsPermission => button("Allow again").on_click(again),
            State::ApiDisabled => {
                let url = found.enable_url.clone()?;
                button("Turn on").on_click(move |_, _, cx| cx.open_url(&url))
            }
            State::BlockedByAdmin => {
                let text = trf(
                    "Please mark this Google app as Trusted in the Admin console (Security › API controls › Manage third-party app access): {}",
                    &[&account.client_id],
                );
                button("Copy for your admin").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                })
            }
            State::Error => {
                let email = account.email.clone();
                button("Check again").on_click(cx.listener(move |this, _, _, cx| {
                    let email = email.clone();
                    this.google_work(move |host| host.recheck(&email).map(|()| None), cx);
                }))
            }
        })
    }

    /// Adding services to an account: they are turned on for the team once, then the person signs in again.
    fn google_adding(&self, view: &View, cx: &Context<Self>) -> Option<Div> {
        let (email, picked) = self.settings.google.adding.as_ref()?;
        let account = view.accounts.iter().find(|one| one.email == *email)?;
        let have = choices_of(account);
        let offered: Vec<Choice> = Choice::ALL
            .into_iter()
            .filter(|choice| !have.contains(choice))
            .collect();
        let note = if offered.is_empty() {
            tr("Your bots can already use every service.").to_owned()
        } else {
            let names: Vec<&str> = have.iter().map(|&choice| choice_label(choice)).collect();
            trf(
                "Sign in once more to let your bots use it. {} keeps working while you do.",
                &[&names.join(", ")],
            )
        };
        let project = account.project_id.clone();
        let enable = enable_url(picked, project.as_deref(), email);
        let (email, all) = (email.clone(), [have, picked.clone()].concat());
        let empty = picked.is_empty();
        Some(
            div()
                .debug_selector(|| "google-adding".to_owned())
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("Add a Google service")))
                .child(muted(note, cx))
                .when(!offered.is_empty(), |card| {
                    card.child(Self::google_services(
                        &offered,
                        picked,
                        |this, choice, ticked| {
                            if let Some((_, picked)) = &mut this.settings.google.adding {
                                picked.retain(|one| *one != choice);
                                picked.extend(ticked.then_some(choice));
                            }
                        },
                        cx,
                    ))
                    .child(muted(
                        tr("If you set up your team’s Google app, turn the new services on for the team."),
                        cx,
                    ))
                    .child(
                        Button::new("google-open-console")
                            .link()
                            .xsmall()
                            .icon(IconName::ExternalLink)
                            .label(tr("Open Google"))
                            .when(!empty, |button| {
                                button.on_click(move |_, _, cx| cx.open_url(&enable))
                            }),
                    )
                    .child(muted(
                        tr("Sign in again. Anything still off for your team gets a Turn on button."),
                        cx,
                    ))
                })
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("google-not-now")
                                .ghost()
                                .small()
                                .label(tr("Not now"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.google.adding = None;
                                    cx.notify();
                                })),
                        )
                        .children((!offered.is_empty()).then(|| {
                            Button::new("google-sign-in-again")
                                .primary()
                                .small()
                                .label(tr("Sign in again"))
                                .disabled(empty)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let email = Some(email.clone());
                                    this.google_sign_in(email, all.clone(), window, cx);
                                }))
                        })),
                ),
        )
    }

    /// Where there is no app yet: the file of the team's is taken here.
    fn google_import(card: Div, cx: &Context<Self>) -> Div {
        card.drag_over::<ExternalPaths>(|card, _, _, cx| card.bg(cx.theme().drop_target))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(file) = paths.paths().first() {
                    this.import_google_file(file.clone(), cx);
                }
            }))
            .child(muted(tr("Have a setup file from your team?"), cx))
            .child(marked(
                "google-import",
                Button::new("google-import")
                    .outline()
                    .small()
                    .label(tr("Import file"))
                    .on_click(cx.listener(|_, _, window, cx| {
                        Self::pick_google_file(window, cx);
                    })),
            ))
    }

    /// Where there is no app yet: a setup in the chat of the bot that is shown, else of the first one.
    fn google_set_up(&self, card: Div, cx: &Context<Self>) -> Div {
        let bot = self.bot_here().or_else(|| self.bots.list.first()).cloned();
        let (label, opens) = bot.as_ref().map_or_else(
            || (tr("New bot"), None),
            |bot| {
                let opens = trf("Opens {}’s chat", &[&bot.name]);
                (tr("Set up Google"), Some(opens))
            },
        );
        let button = marked(
            "google-set-up",
            Button::new("google-set-up")
                .primary()
                .small()
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_up_google_from_settings(bot.as_ref(), false, window, cx);
                })),
        );
        card.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(button)
                .children(opens.map(|opens| muted(opens, cx))),
        )
        .child(muted(tr("About 10 minutes"), cx))
    }

    /// Start a setup in the chat of `bot`; without one, once one is made.
    fn set_up_google_from_settings(
        &mut self,
        bot: Option<&Bot>,
        new_app: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay == Some(Overlay::Settings) {
            self.toggle_settings(window, cx);
        }
        if let Some(bot) = bot {
            self.start_google_setup(bot, "settings", new_app, window, cx);
        } else {
            self.ask_new_bot(window, cx);
            self.bots.setups.for_new_bot = Some(new_app);
        }
    }

    /// The first sign-in: the services, and "Connect Google".
    fn google_first(&self, card: Div, cx: &Context<Self>) -> Div {
        let page = &self.settings.google;
        let picked = page.picked.clone().unwrap_or_else(|| vec![Choice::Gmail]);
        let card = card
            .child(tr("Your team’s Google app is added"))
            .child(Self::google_services(
                &Choice::ALL,
                &picked,
                |this, choice, ticked| {
                    let picked = this
                        .settings
                        .google
                        .picked
                        .get_or_insert_with(|| vec![Choice::Gmail]);
                    picked.retain(|one| *one != choice);
                    picked.extend(ticked.then_some(choice));
                },
                cx,
            ));
        match &page.waiting {
            Some(waiting) => card.child(Self::google_waiting(waiting, cx)),
            None => card.child(marked(
                "google-connect",
                Button::new("google-connect")
                    .primary()
                    .small()
                    .label(tr("Connect Google"))
                    .disabled(picked.is_empty())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.google_sign_in(None, picked.clone(), window, cx);
                    })),
            )),
        }
    }

    /// The card of Google.
    pub(super) fn google_card(&self, sought: &str, cx: &Context<Self>) -> Option<Div> {
        let words = format!("google gmail drive {} bots", tr("Calendar")).to_lowercase();
        if !sought.is_empty() && !words.contains(sought) {
            return None;
        }
        let page = &self.settings.google;
        if !page.asked.replace(true) {
            self.read_google(cx);
        }
        let card = div()
            .debug_selector(|| "google-card".to_owned())
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .p_4();
        let Some(view) = &page.view else {
            return Some(card.child(muted("Google", cx)));
        };
        let no_app = matches!(view, Ok(view) if view.client.is_none());
        let title = if no_app {
            tr("Connect Google")
        } else {
            "Google"
        };
        let description = if no_app {
            tr(
                "Give your bots access to Gmail, Calendar and Drive. Your sign-in stays on this computer.",
            )
        } else {
            tr(
                "Let your bots use Gmail, Calendar and Drive as you. Your Google sign-in stays on this computer.",
            )
        };
        let card = card.child(
            div()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(muted(description, cx)),
        );
        let failed = page.failed.clone().map(|why| {
            div()
                .debug_selector(|| "google-failed".to_owned())
                .text_xs()
                .text_color(cx.theme().danger)
                .child(why)
        });
        let said = page.said.clone().map(|said| muted(said, cx));
        let card = match view {
            Err(why) => card.child(muted(why.clone(), cx)).child(
                Button::new("google-retry")
                    .outline()
                    .small()
                    .label(tr("Try again"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.google.changed();
                        cx.notify();
                    })),
            ),
            Ok(view) => match &view.client {
                None => Self::google_import(self.google_set_up(card, cx), cx),
                Some(_) if view.accounts.is_empty() => self.google_first(card, cx),
                Some(client) => self.google_accounts(card, view, client, cx),
            },
        };
        Some(card.children(failed).children(said))
    }

    /// The accounts as rows, then "Use another account" and "Share setup" under them.
    fn google_accounts(&self, card: Div, view: &View, client: &Client, cx: &Context<Self>) -> Div {
        let page = &self.settings.google;
        let rows = view.accounts.iter().enumerate().map(|(number, account)| {
            let default = view.default.as_deref() == Some(account.email.as_str());
            Self::google_account_row(number, account, default, cx)
        });
        let fallback = view
            .accounts
            .iter()
            .find(|one| view.default.as_deref() == Some(one.email.as_str()));
        let choices = sign_in_choices(fallback);
        let names: Vec<&str> = view
            .bots
            .iter()
            .filter_map(|folder| {
                let bot = self.bots.list.iter().find(|bot| &bot.folder == folder);
                bot.map(|bot| bot.name.as_str())
            })
            .collect();
        let on = if names.is_empty() {
            tr("Turn Google on for a bot from the bot’s Connectors.").to_owned()
        } else {
            trf("On for {}.", &[&names.join(", ")])
        };
        let client = client.clone();
        card.child(div().w_full().flex().flex_col().gap_1().children(rows))
            .children(self.google_adding(view, cx))
            .children(
                page.waiting
                    .as_ref()
                    .map(|waiting| Self::google_waiting(waiting, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(
                        page.waiting
                            .is_none()
                            .then(|| self.google_another(choices, cx)),
                    )
                    .child(
                        Button::new("google-share")
                            .outline()
                            .small()
                            .label(tr("Share setup"))
                            .on_click(cx.listener(move |_, _, window, cx| {
                                Self::share_google_app(&client, window, cx);
                            })),
                    ),
            )
            .child(muted(on, cx))
    }
}

impl Workbench {
    /// "Use another account": sign in through the app that is here, or set up a new one first.
    fn google_another(&self, choices: Vec<Choice>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let bot = self.bot_here().or_else(|| self.bots.list.first()).cloned();
        let workbench = cx.weak_entity();
        Button::new("google-another")
            .outline()
            .small()
            .label(tr("Use another account"))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let (sign_in, new_app) = (workbench.clone(), workbench.clone());
                let (choices, bot) = (choices.clone(), bot.clone());
                let entry = |title: &'static str, detail: &'static str| {
                    PopupMenuItem::element(move |_, cx| {
                        div().child(tr(title)).child(muted(tr(detail), cx))
                    })
                };
                menu.item(
                    entry("Sign in with Google", "Uses your current Google app").on_click(
                        move |_, window, cx| {
                            let choices = choices.clone();
                            let _ = sign_in.update(cx, |this, cx| {
                                this.google_sign_in(None, choices, window, cx);
                            });
                        },
                    ),
                )
                .item(
                    entry(
                        "Set up a new Google app",
                        "If your current app doesn’t work for this account or organization",
                    )
                    .on_click(move |_, window, cx| {
                        let _ = new_app.update(cx, |this, cx| {
                            this.cancel_google_sign_in(cx);
                            this.set_up_google_from_settings(bot.as_ref(), true, window, cx);
                        });
                    }),
                )
            })
    }
}

/// What an entry of the menu of an account does.
type Run = Box<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

/// The page of Google's console that turns the APIs of `picked` on, for the account `email`. Name lookup comes with
/// any of them.
fn enable_url(picked: &[Choice], project: Option<&str>, email: &str) -> String {
    let apis: Vec<&str> = std::iter::once(Service::Contacts)
        .chain(
            Choice::ALL
                .into_iter()
                .filter(|c| picked.contains(c))
                .flat_map(|choice| {
                    match choice {
                        Choice::Gmail => &[Service::Gmail][..],
                        Choice::Calendar => &[Service::Calendar][..],
                        Choice::Files => &[Service::Drive, Service::Docs, Service::Sheets][..],
                    }
                    .iter()
                    .copied()
                }),
        )
        .map(Service::api)
        .collect();
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("apiid", &apis.join(","));
    if let Some(project) = project {
        query.append_pair("project", project);
    }
    query.append_pair("authuser", email);
    format!(
        "https://console.cloud.google.com/apis/enableflow?{}",
        query.finish()
    )
}

/// Write the file of an app, which holds its secret, for its owner only.
fn save(file: &Path, text: &str) -> std::io::Result<()> {
    let mut written = fs::File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)?;
    written.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::{TestAppContext, VisualTestContext};

    use super::super::{Section, SettingsFiles};
    use super::{Choice, enable_url};
    use crate::google::tests::{host, part, root, signing_in, visit};
    use crate::workbench::tests::{press, workbench};

    const APP: &str = r#"{"installed":{"client_id":"c.apps.googleusercontent.com","client_secret":"client-secret"}}"#;

    /// Wait for what is read or asked on other threads until `shown` is there.
    fn wait(shown: &'static str, cx: &mut VisualTestContext) {
        for _ in 0..200 {
            cx.run_until_parked();
            if cx.debug_bounds(shown).is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("{shown} is not shown");
    }

    #[gpui_kit::test]
    fn google_is_set_up_signed_in_and_taken_off_on_the_page_of_bots(cx: &mut TestAppContext) {
        let root = root("page");
        let (google, asked) = host("page-host", signing_in);
        fs::write(root.join("app.json"), APP).expect("written");
        let (view, cx) = workbench(cx);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.set_settings_files(Some(SettingsFiles {
                    user: root.join("config.toml"),
                    managed: root.join("managed.toml"),
                }));
                this.settings.google.host = Some(google.clone());
                this.open_settings_at(Section::Bots, window, cx);
            });
        });
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(1600.)));
        wait("google-import", cx);
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                this.import_google_file(root.join("app.json"), cx);
            });
        });
        wait("google-connect", cx);

        // A sign-in that is given up keeps nothing.
        press("google-connect", cx);
        // The page to open comes from another thread and moves the buttons: they are pressed once it is there.
        wait("google-open-again", cx);
        press("google-cancel", cx);
        assert!(cx.debug_bounds("google-waiting").is_none());
        press("google-connect", cx);
        wait("google-open-again", cx);
        let page = cx.update(|_, cx| {
            let waiting = view.read(cx).settings.google.waiting.as_ref();
            waiting.and_then(|w| w.page.clone()).expect("page")
        });
        let redirect = part(&page, "redirect_uri=");
        let port = redirect
            .split(':')
            .nth(2)
            .and_then(|rest| rest.split('/').next())
            .and_then(|port| port.parse().ok())
            .expect("port");
        let path = &redirect[redirect.find("/google").expect("path")..];
        let state = part(&page, "state=");
        visit(port, &format!("{path}?state={state}&code=good"));
        wait("google-account-0", cx);
        assert_eq!(google.store.accounts().expect("read").len(), 1);
        assert!(
            asked
                .lock()
                .expect("asked")
                .iter()
                .any(|one| one.line.contains("/token"))
        );

        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.confirm_google_disconnect("me@example.org".to_owned(), false, window, cx);
            });
        });
        press("google-disconnect-confirm", cx);
        wait("google-connect", cx);
        assert_eq!(google.store.accounts().expect("read").len(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_console_turns_on_only_the_apis_that_were_picked() {
        assert_eq!(
            enable_url(&[Choice::Calendar], Some("team-1"), "me@example.org"),
            "https://console.cloud.google.com/apis/enableflow?apiid=people.googleapis.com\
             %2Ccalendar-json.googleapis.com&project=team-1&authuser=me%40example.org"
        );
    }
}
