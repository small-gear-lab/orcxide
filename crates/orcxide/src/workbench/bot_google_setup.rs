// The cards of a Google setup in a bot's chat, ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/renderer/src/components/bots/google/setup-cards/GoogleSetupChoiceCards.tsx
//   src/renderer/src/components/bots/google/setup-cards/GoogleSetupProgressCards.tsx
//   src/renderer/src/components/bots/google/setup-cards/GoogleSetupConnectCards.tsx
//   src/renderer/src/components/bots/google/setup-cards/GoogleSetupBlockerPanel.tsx
//   src/renderer/src/components/bots/google/setup-cards/GoogleSetupKeyImport.tsx
//   src/renderer/src/components/bots/google/setup-cards/GoogleSetupCardParts.tsx
//   src/renderer/src/components/bots/google/setup-cards/google-setup-blocker-copy.ts
//   src/renderer/src/components/bots/google/setup-cards/google-setup-card-copy.ts
//   src/renderer/src/components/bots/google/google-copy.ts
//   src/renderer/src/components/bots/google/use-google-setup-start.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The setup of Google as its owner sees it: each card draws from the run, so it locks and updates itself. A click
//! records the answer and tells the bot; "Card google-setup/…" is what the bot reads, which the chat view leaves out.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Bot, CardKind, ChatCard, ChatResults, HomeChat};

use super::Workbench;
use super::bot_cards::Card;
use super::settings::Section;
use crate::google::Host;
use crate::google::readiness::{Readiness, State};
use crate::google::scopes::Choice;
use crate::google::setup::blocker::{self, Action, Blocker, Why};
use crate::google::setup::cards::{self, Card as Shown, Standing, StepView};
use crate::google::setup::key;
use crate::google::setup::runs::Change;
use crate::google::setup::{Asked, By, Kind, Mode, Run, RunState, Status, Step, console};
use crate::google::store::{Access, Account};
use crate::i18n::{tr, trf};

/// How often the runs and the computer's Google are read while a chat shows a setup.
const READ_AGAIN: Duration = Duration::from_secs(3);
const CHANGED: &str = "This Google setup card changed. Use the latest card in Home.";

/// A bot's run and the computer's Google as they were last read.
#[derive(Debug, Clone)]
pub(super) struct Read {
    run: Run,
    google: blocker::View,
}

/// A sign-in that waits for Google's page.
struct SigningIn {
    page: Option<String>,
    cancelled: Arc<AtomicBool>,
}

/// What the cards of one run keep between draws.
#[derive(Default)]
struct Ui {
    reopened: Vec<Asked>,
    picked: Option<Vec<Choice>>,
    busy: bool,
    failed: Option<String>,
    signing: Option<SigningIn>,
    /// Signed in just now: the accounts that the bot may use are picked before the setup is told.
    chosen: Option<Vec<String>>,
}

#[derive(Default)]
pub(super) struct Setups {
    /// By the folder of the bot.
    read: HashMap<String, Read>,
    /// By the id of the run.
    ui: HashMap<String, Ui>,
    read_at: Option<Instant>,
    reading: bool,
    /// A setup waits for the bot that is being made; whether it is of a new app.
    pub(super) for_new_bot: Option<bool>,
    /// Where downloaded keys are looked for, when it is not the user's Downloads directory.
    pub(super) downloads: Option<PathBuf>,
    /// The downloads already looked at.
    seen: BTreeSet<String>,
}

impl Setups {
    /// A card was written: what it draws from is read at once.
    pub(super) const fn stale(&mut self) {
        self.read_at = None;
    }

    fn downloads(&self) -> Option<PathBuf> {
        self.downloads
            .clone()
            .or_else(crate::browser::downloads::of_user)
    }
}

/// What came of a sign-in for a card.
enum Then {
    /// The connect card: pick the accounts.
    Pick,
    /// A blocker's Allow or Sign in again: the bot checks again.
    Resume,
    /// "Add a service" of the connected card.
    Nothing,
}

fn choice_words(choice: Choice) -> &'static str {
    match choice {
        Choice::Gmail => "Gmail",
        Choice::Calendar => tr("Calendar"),
        Choice::Files => tr("Drive, Docs and Sheets"),
    }
}

/// "A and B", or "A, B, and C".
fn listed(choices: &[Choice]) -> String {
    let words: Vec<&str> = choices.iter().map(|&choice| choice_words(choice)).collect();
    match words[..] {
        [] => String::new(),
        [one] => one.to_owned(),
        [one, two] => trf("{} and {}", &[one, two]),
        [ref before @ .., last] => trf("{}, and {}", &[&before.join(", "), last]),
    }
}

fn step_title(step: Step, choices: &[Choice]) -> String {
    match step {
        Step::Account => tr("Sign in to Google").to_owned(),
        Step::Connect => tr("Connect and check").to_owned(),
        Step::Project => tr("Create a project").to_owned(),
        Step::Apis => trf("Turn on {}", &[&listed(choices)]),
        Step::Branding => tr("Set up Google’s sign-in screen").to_owned(),
        Step::Links => tr("Add your app’s links").to_owned(),
        Step::Publish => tr("Publish the app").to_owned(),
        Step::Client => tr("Create the app’s key").to_owned(),
    }
}

/// What the person does on a step, one line each; key words stand between `<b>` and `</b>`.
fn step_notes(step: Step, kind: Option<Kind>) -> Vec<&'static str> {
    match step {
        Step::Account | Step::Connect => Vec::new(),
        Step::Project => vec![
            tr("Check the account at the top right is the one you want."),
            tr("Click <b>Create</b>. The name doesn’t matter."),
        ],
        Step::Apis => vec![
            tr("Check the project at the top is the one you just made."),
            tr("Click <b>Next</b>, then <b>Enable</b>."),
        ],
        Step::Branding => vec![
            tr("Click <b>Get started</b>."),
            tr("App name <b>orcxide</b>, and your email as the support email."),
            match kind {
                Some(Kind::Personal) => tr("Audience: <b>External</b>."),
                Some(Kind::Work) => tr("Audience: <b>Internal</b>."),
                None => tr(
                    "Audience: <b>External</b> for a Gmail account, <b>Internal</b> for a work account.",
                ),
            },
            tr("Your email as the contact email."),
            tr(
                "Tick <b>I agree to the Google API Services: User Data Policy</b>, then <b>Create</b>.",
            ),
        ],
        Step::Links => vec![
            tr("Under <b>App domain</b>, paste the home page and privacy policy links."),
            tr("Under <b>Authorized domains</b>, add the domain."),
            tr("Click <b>Save</b>."),
        ],
        Step::Publish => vec![
            tr("Click <b>Publish app</b>, then <b>Confirm</b>."),
            tr("A published app keeps you signed in past 7 days."),
        ],
        Step::Client => vec![
            tr("Application type: <b>Desktop app</b>, then <b>Create</b>."),
            tr("If you see <b>Use this client for an AI-powered agent</b>, tick it."),
            tr("Click <b>Download JSON</b>. orcxide saves the key."),
        ],
    }
}

/// The text without its `<b>` marks, and where the words that stood in them are.
fn marked(text: &str) -> (String, Vec<Range<usize>>) {
    let mut plain = String::new();
    let mut bold = Vec::new();
    let mut parts = text.split("<b>");
    plain.push_str(parts.next().unwrap_or_default());
    for part in parts {
        let (inside, after) = part.split_once("</b>").unwrap_or((part, ""));
        bold.push(plain.len()..plain.len() + inside.len());
        plain.push_str(inside);
        plain.push_str(after);
    }
    (plain, bold)
}

fn action_text(action: &Action) -> String {
    match action {
        Action::Allow(services) if services.len() <= blocker::ALLOW_NAMES_UP_TO => {
            trf("Allow {}", &[&listed(services)])
        }
        Action::Allow(_) | Action::SignInAgain(None) => tr("Sign in again").to_owned(),
        Action::KeepAccount(email) => trf("Keep {}", &[email]),
        Action::SignInAgain(Some(email)) => trf("Sign in as {}", &[email]),
        Action::MakeNewKey => tr("Make a new key").to_owned(),
        Action::ImportKey => tr("Import a key file").to_owned(),
        Action::ContinueWithout(_) => tr("Continue without them").to_owned(),
        Action::TurnOn(_) => tr("Turn on").to_owned(),
        Action::CopyForAdmin => tr("Copy for your admin").to_owned(),
        Action::CheckAgain => tr("Check again").to_owned(),
        Action::Continue => tr("Continue").to_owned(),
        Action::StartOver => tr("Start over").to_owned(),
        Action::LetMe(_) => tr("Let me do this one").to_owned(),
        Action::Done(_) => tr("Done").to_owned(),
    }
}

fn blocker_text(found: &Blocker) -> String {
    match &found.why {
        Why::Stopped { reason, .. } => reason.as_ref().map_or_else(
            || tr("Setup stopped.").to_owned(),
            |reason| trf("Setup stopped: {}", &[reason]),
        ),
        Why::Paused(step) => trf(
            "The setup paused at {}. Everything so far is saved.",
            &[&step_title(*step, &[])],
        ),
        Why::NeedsUser { step, note } => note
            .clone()
            .unwrap_or_else(|| trf("Your turn: {}.", &[&step_title(*step, &[])])),
        Why::NoKey => tr("orcxide needs the app’s key first.").to_owned(),
        Why::KeyGone => {
            tr("This app’s key no longer works: it was removed in Google Cloud.").to_owned()
        }
        Why::KeyOtherProject { key, project } => {
            trf("The saved key is for project {}, not {}.", &[key, project])
        }
        Why::OtherAccount { signed_in, wanted } => trf(
            "You signed in as {}; this setup was for {}.",
            &[signed_in, wanted],
        ),
        Why::SignedOut(email) => trf("The sign-in for {} ended.", &[email]),
        Why::NeedsPermission(services) => trf(
            "Almost there: allow {}. Google shows a box for each one; tick them all.",
            &[&listed(services)],
        ),
        Why::ApiOff(services) => trf("{} is turned off in Google Cloud.", &[&listed(services)]),
        Why::AdminBlocked(services) => trf(
            "Your company’s Google admin blocked {}.",
            &[&listed(services)],
        ),
        Why::CheckFailed(services) => trf("orcxide couldn’t check {}.", &[&listed(services)]),
    }
}

fn mode_words(mode: Mode, bot: &str) -> (String, String) {
    match mode {
        Mode::DoItForMe => (
            tr("Do it for me").to_owned(),
            trf("{} clicks through it", &[bot]),
        ),
        Mode::GuideBrowser => (
            tr("Guide me in my browser").to_owned(),
            tr("You click, in your browser").to_owned(),
        ),
        Mode::GuideHere | Mode::Unchosen => (
            tr("Guide me here").to_owned(),
            tr("You click, in orcxide").to_owned(),
        ),
    }
}

fn small(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn title(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::MEDIUM).child(text.into())
}

fn receipt(text: String, cx: &App) -> Div {
    div()
        .flex()
        .gap_2()
        .px_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn frame(heading: &'static str, trailing: Option<String>, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap_1()
        .p_3()
        .rounded_xl()
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .w_full()
                .flex()
                .justify_between()
                .child(small(tr(heading), cx))
                .children(trailing.map(|trailing| small(trailing, cx))),
        )
}

fn owner_step(number: u8) -> String {
    trf("Step {} of 3", &[&number.to_string()])
}

/// The numbered lines of what a step asks for, with what to click in bold.
fn setup_notes(notes: impl IntoIterator<Item = &'static str>) -> impl Iterator<Item = Div> {
    notes.into_iter().enumerate().map(|(at, note)| {
        let (text, bold) = marked(note);
        let weight = HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            ..HighlightStyle::default()
        };
        let text =
            StyledText::new(text).with_highlights(bold.into_iter().map(|range| (range, weight)));
        div()
            .flex()
            .gap_2()
            .text_xs()
            .child(format!("{}.", at + 1))
            .child(div().flex_1().min_w_0().child(text))
    })
}

/// What a card draws with.
struct Drawn<'a> {
    bot: &'a Bot,
    /// The id of the card of the chat.
    id: u64,
    read: &'a Read,
    ui: Option<&'a Ui>,
    newest: bool,
}

impl Drawn<'_> {
    const fn run(&self) -> &Run {
        &self.read.run
    }

    fn busy(&self) -> bool {
        self.ui.is_some_and(|ui| ui.busy)
    }

    fn reopened(&self, card: Asked) -> bool {
        self.ui.is_some_and(|ui| ui.reopened.contains(&card))
    }

    /// A choice card takes no clicks once answered (until reopened) or once the run ended.
    fn locked(&self, card: Asked, answered: bool) -> bool {
        !self.run().running() || answered && !self.reopened(card)
    }

    /// A button that is found by the card and `name`, and does `press`.
    fn button(
        &self,
        name: &str,
        label: impl Into<SharedString>,
        press: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
        cx: &Context<Workbench>,
    ) -> Button {
        let id = format!("setup-{}-{name}", self.id);
        Button::new(SharedString::from(id))
            .outline()
            .small()
            .label(label.into())
            .disabled(self.busy())
            .on_click(cx.listener(move |this, _, window, cx| press(this, window, cx)))
    }

    /// A button that records `values` on the card `asked`.
    fn answers(
        &self,
        name: &str,
        label: impl Into<SharedString>,
        asked: Asked,
        values: Vec<String>,
        cx: &Context<Workbench>,
    ) -> Button {
        let (folder, run) = (self.bot.folder.clone(), self.run().id.clone());
        self.button(
            name,
            label,
            move |this, _, cx| this.answer_setup(&folder, &run, asked, values.clone(), cx),
            cx,
        )
    }

    /// The receipt of an answered choice, with Change while the bot has not started in Google Cloud.
    fn chose(&self, what: String, asked: Asked, cx: &Context<Workbench>) -> Div {
        let changeable = self.newest
            && self.run().running()
            && self.run().status(Step::Project) == Status::Pending;
        let run = self.run().id.clone();
        receipt(what, cx).children(changeable.then(|| {
            self.button(
                "change",
                tr("Change"),
                move |this, _, cx| {
                    let ui = this.bots.setups.ui.entry(run.clone()).or_default();
                    ui.reopened.push(asked);
                    cx.notify();
                },
                cx,
            )
            .link()
            .xsmall()
        }))
    }
}

impl Workbench {
    /// The card of a Google setup, as `card` of the chat of `bot` keeps it.
    pub(super) fn setup_card(
        &self,
        bot: &Bot,
        card: &ChatCard,
        cx: &Context<Self>,
    ) -> Option<Card> {
        let CardKind::GoogleSetup {
            run,
            card: key,
            copy,
        } = &card.card
        else {
            return None;
        };
        let shown = Shown::of_key(key)?;
        let id = card.id;
        let read = self.bots.setups.read.get(&bot.folder)?;
        let (element, waits) = if read.run.id == *run {
            let drawn = Drawn {
                bot,
                id,
                read,
                ui: self.bots.setups.ui.get(run),
                newest: read.run.card_copies.get(key) == Some(copy),
            };
            let waits = drawn.newest && cards::waiting(&read.run) == Some(shown);
            let element = match shown {
                Shown::Path => Self::setup_path(&drawn, cx),
                Shown::Account => Self::setup_account(&drawn, cx),
                Shown::Services => Self::setup_services(&drawn, cx),
                Shown::Progress => self.setup_progress(&drawn, cx),
                Shown::Step(step) => Self::setup_step(&drawn, step, cx),
                Shown::Connect => self.setup_connect(&drawn, cx),
                Shown::Connected => Self::setup_connected(&drawn, cx),
            };
            (element, waits)
        } else {
            let ended = small(tr("This Google setup ended."), cx);
            (ended, false)
        };
        let element = element
            .debug_selector(move || format!("card-setup-{id}"))
            .into_any_element();
        Some(Card {
            at: card.at,
            waits,
            element,
        })
    }

    fn setup_path(drawn: &Drawn<'_>, cx: &Context<Self>) -> Div {
        let answered = drawn.run().answers.get(&Asked::Path);
        let answered = answered.and_then(|answer| answer.values.first());
        let locked = drawn.locked(Asked::Path, answered.is_some());
        let moved = !drawn.newest && !locked;
        let chosen = answered.and_then(|value| Mode::chosen(value));
        let choices = Mode::CHOICES.into_iter().map(|mode| {
            let (name, note) = mode_words(mode, &drawn.bot.name);
            let picked = locked && chosen == Some(mode);
            drawn
                .answers(
                    mode.name(),
                    format!("{name} · {note}"),
                    Asked::Path,
                    vec![mode.name().to_owned()],
                    cx,
                )
                .when(picked, ButtonVariants::primary)
                .when(locked || moved, |button| button.disabled(true))
        });
        let (folder, run) = (drawn.bot.folder.clone(), drawn.run().id.clone());
        let footer = (!locked && !moved).then(|| {
            div()
                .w_full()
                .flex()
                .justify_between()
                .child(
                    drawn
                        .button(
                            "import",
                            tr("Import setup file"),
                            move |_, window, cx| {
                                Self::import_setup_file(&folder, &run, true, window, cx);
                            },
                            cx,
                        )
                        .ghost(),
                )
                .child(drawn.answers(
                    "not-now",
                    tr("Not now"),
                    Asked::Path,
                    vec!["not-now".to_owned()],
                    cx,
                ))
        });
        let failed = drawn.ui.and_then(|ui| ui.failed.clone());
        let card = frame("Connect Google", Some(owner_step(1)), cx)
            .child(title(tr("How should we set it up?")))
            .child(small(
                tr("You create your own Google app, so your sign-in stays on your computer."),
                cx,
            ))
            .children(moved.then(|| small(tr("Continued further down."), cx)))
            .children(choices)
            .children(
                failed
                    .filter(|_| !locked)
                    .map(|why| small(why, cx).text_color(cx.theme().danger)),
            )
            .children(footer);
        let said = answered.filter(|_| locked).map(|value| {
            let what = match value.as_str() {
                "not-now" => tr("✓ Dismissed").to_owned(),
                "import" => tr("✓ You added your team’s file").to_owned(),
                _ => {
                    let chosen = chosen.map(|mode| mode_words(mode, &drawn.bot.name).0);
                    trf(
                        "✓ You chose {}",
                        &[&chosen.unwrap_or_else(|| value.clone())],
                    )
                }
            };
            drawn.chose(what, Asked::Path, cx)
        });
        div().flex().flex_col().gap_1().child(card).children(said)
    }

    fn setup_account(drawn: &Drawn<'_>, cx: &Context<Self>) -> Div {
        let answered = drawn.run().answers.get(&Asked::Account);
        let answered = answered.and_then(|answer| answer.values.first());
        let locked = drawn.locked(Asked::Account, answered.is_some());
        let rows = drawn.run().accounts.iter().enumerate().map(|(at, email)| {
            let domain = email.rsplit_once('@').map_or("", |(_, domain)| domain);
            let personal = ["gmail.com", "googlemail.com"]
                .iter()
                .any(|one| domain.eq_ignore_ascii_case(one));
            let note = if personal {
                tr("Personal account")
            } else {
                tr("Work account")
            };
            drawn
                .answers(
                    &format!("account-{at}"),
                    format!("{email} · {note}"),
                    Asked::Account,
                    vec![email.clone()],
                    cx,
                )
                .when(locked && answered == Some(email), ButtonVariants::primary)
                .when(locked, |button| button.disabled(true))
        });
        let card = frame("Setting up Google", None, cx)
            .child(title(tr("Which Google account should I use?")))
            .children(rows)
            .child(small(
                tr("Every Google Cloud page opens as the account you pick."),
                cx,
            ));
        let said = answered
            .filter(|_| locked)
            .map(|value| drawn.chose(trf("✓ You chose {}", &[value]), Asked::Account, cx));
        div().flex().flex_col().gap_1().child(card).children(said)
    }

    fn setup_services(drawn: &Drawn<'_>, cx: &Context<Self>) -> Div {
        let answered = drawn.run().answers.get(&Asked::Services).map(|answer| {
            Choice::ALL
                .into_iter()
                .filter(|choice| answer.values.iter().any(|v| v == choice.name()))
                .collect::<Vec<_>>()
        });
        let locked = drawn.locked(Asked::Services, answered.is_some());
        let picked = drawn.ui.and_then(|ui| ui.picked.clone());
        let picked = picked
            .or_else(|| answered.clone())
            .unwrap_or_else(|| vec![Choice::Gmail]);
        let shown = if locked {
            answered.clone().unwrap_or_else(|| picked.clone())
        } else {
            picked.clone()
        };
        let boxes = Choice::ALL.into_iter().map(|choice| {
            let (run, picked) = (drawn.run().id.clone(), picked.clone());
            let id = format!("setup-{}-{}", drawn.id, choice.name());
            Checkbox::new(SharedString::from(id))
                .checked(shown.contains(&choice))
                .disabled(locked || drawn.busy())
                .label(choice_words(choice))
                .on_click(cx.listener(move |this, ticked: &bool, _, cx| {
                    let mut picked = picked.clone();
                    picked.retain(|one| *one != choice);
                    picked.extend(ticked.then_some(choice));
                    this.bots.setups.ui.entry(run.clone()).or_default().picked = Some(picked);
                    cx.notify();
                }))
        });
        let values: Vec<String> = picked.iter().map(|c| c.name().to_owned()).collect();
        let empty = values.is_empty();
        let go = (!locked).then(|| {
            drawn
                .answers("continue", tr("Continue"), Asked::Services, values, cx)
                .primary()
                .when(empty, |button| button.disabled(true))
        });
        let card = frame("Connect Google", Some(owner_step(2)), cx)
            .child(title(tr("Which Google services should I use?")))
            .children(boxes)
            .child(small(
                tr("With any of these, I can find people by name. You can add more later."),
                cx,
            ))
            .children(go);
        let said = answered.filter(|_| locked).map(|chosen| {
            let what = trf("✓ You chose {}", &[&listed(&chosen)]);
            drawn.chose(what, Asked::Services, cx)
        });
        div().flex().flex_col().gap_1().child(card).children(said)
    }

    /// Where the setup is stuck, with the buttons that move it on.
    fn google_setup_panel(drawn: &Drawn<'_>, found: &Blocker, cx: &Context<Self>) -> Div {
        let buttons = found.actions.iter().enumerate().map(|(at, action)| {
            let (folder, run) = (drawn.bot.folder.clone(), drawn.run().id.clone());
            let action = action.clone();
            let label = action_text(&action);
            let button = drawn.button(
                &format!("fix-{at}"),
                label,
                move |this, window, cx| {
                    this.press_blocker(&folder, &run, &action, window, cx);
                },
                cx,
            );
            if at == 0 {
                button.primary()
            } else {
                button.link()
            }
        });
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(title(blocker_text(found)))
            .children(
                drawn
                    .ui
                    .and_then(|ui| ui.failed.clone())
                    .map(|why| small(why, cx).text_color(cx.theme().danger)),
            )
            .child(div().flex().flex_wrap().gap_2().children(buttons))
    }

    /// Whether a turn runs in the bot's Home Chat.
    fn setup_turn(&self, bot: &Bot) -> bool {
        let chat = HomeChat::read(&bot.home).and_then(|home| home.tab);
        chat.is_some_and(|chat| self.bots.turns.contains_key(&chat))
    }

    fn setup_blocker(&self, drawn: &Drawn<'_>) -> Option<Blocker> {
        let turn = self.setup_turn(drawn.bot);
        let now = crate::google::now();
        blocker::blocker(drawn.run(), Some(&drawn.read.google), Some(turn), now)
    }

    /// A step in the list of a setup.
    fn setup_row(
        drawn: &Drawn<'_>,
        at: usize,
        step: Step,
        switch_account: bool,
        cx: &Context<Self>,
    ) -> Div {
        let run = drawn.run();
        let services = run.services.clone().unwrap_or_default();
        let entry = run.steps.get(&step);
        let status = cards::shown_status(run, step);
        let who = (status == Status::Done).then(|| {
            if entry.and_then(|e| e.by) == Some(By::User) {
                tr("You").to_owned()
            } else {
                drawn.bot.name.clone()
            }
        });
        // A stopped run's open step drops what it asked of the person.
        let note = (status == run.status(step))
            .then(|| entry.and_then(|e| e.note.clone()).or(who))
            .flatten();
        let mark = if status == Status::Done {
            "✓".to_owned()
        } else {
            (at + 1).to_string()
        };
        let color = match status {
            Status::Pending => cx.theme().muted_foreground,
            Status::NeedsUser => cx.theme().warning,
            _ => cx.theme().foreground,
        };
        let switch = (step == Step::Account && switch_account).then(|| {
            drawn
                .answers(
                    "switch",
                    tr("Switch account"),
                    Asked::Account,
                    vec!["other".to_owned()],
                    cx,
                )
                .link()
                .xsmall()
        });
        div()
            .flex()
            .gap_2()
            .child(div().w_4().text_color(color).child(mark))
            .child(
                div()
                    .min_w_0()
                    .child(div().text_color(color).child(step_title(step, &services)))
                    .children(note.map(|note| small(note, cx)))
                    .children(switch),
            )
    }

    /// For a key that orcxide may have missed.
    fn setup_import(drawn: &Drawn<'_>, cx: &Context<Self>) -> Div {
        let (folder, run) = (drawn.bot.folder.clone(), drawn.run().id.clone());
        let button = drawn.button(
            "import-key",
            tr("Import file"),
            move |_, window, cx| {
                Self::import_setup_file(&folder, &run, false, window, cx);
            },
            cx,
        );
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(small(
                tr("Downloaded the key and orcxide didn’t pick it up?"),
                cx,
            ))
            .child(button.link().xsmall())
            .children(
                drawn
                    .ui
                    .and_then(|ui| ui.failed.clone())
                    .map(|why| small(why, cx).text_color(cx.theme().danger)),
            )
    }

    fn setup_progress(&self, drawn: &Drawn<'_>, cx: &Context<Self>) -> Div {
        let run = drawn.run();
        let view = cards::progress(run, self.setup_blocker(drawn), drawn.newest);
        let state = view.state.map(|state| tr(state).to_owned());
        let rows = view
            .steps
            .iter()
            .enumerate()
            .map(|(at, &step)| Self::setup_row(drawn, at, step, view.switch_account, cx));
        let import = view.key_import.then(|| Self::setup_import(drawn, cx));
        let let_me = view.let_me.map(|step| {
            let values = vec!["let-me".to_owned(), step.name().to_owned()];
            drawn
                .answers("let-me", tr("Let me do this one"), Asked::Step, values, cx)
                .link()
        });
        let stop = view.stop.then(|| {
            let (folder, run) = (drawn.bot.folder.clone(), run.id.clone());
            drawn
                .button(
                    "stop",
                    tr("Stop setup"),
                    move |this, _, cx| this.stop_setup(&folder, &run, cx),
                    cx,
                )
                .link()
        });
        let card = frame("Setting up Google", state, cx)
            .children(rows)
            .children(import)
            .children(
                view.panel
                    .as_ref()
                    .map(|found| Self::google_setup_panel(drawn, found, cx)),
            )
            .children(let_me)
            .children(stop);
        let stopped = (run.state == RunState::Cancelled && drawn.newest)
            .then(|| receipt(tr("Setup stopped").to_owned(), cx));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(card)
            .children(stopped)
    }

    /// The links that a personal app's Branding page gets.
    fn setup_links(drawn: &Drawn<'_>, cx: &Context<Self>) -> Div {
        let rows = [
            (tr("Home page"), console::HOME_PAGE),
            (tr("Privacy policy"), console::PRIVACY_POLICY),
            (tr("Authorized domain"), console::AUTHORIZED_DOMAIN),
        ];
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(rows.into_iter().enumerate().map(|(at, (name, value))| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(small(name, cx))
                    .child(div().text_xs().child(value))
                    .child(
                        drawn
                            .button(
                                &format!("copy-{at}"),
                                tr("Copy"),
                                move |_, _, cx| {
                                    let item = ClipboardItem::new_string(value.to_owned());
                                    cx.write_to_clipboard(item);
                                },
                                cx,
                            )
                            .ghost()
                            .xsmall(),
                    )
            }))
            .child(small(
                tr("You’re the owner of this Google app; these links just point to Orca."),
                cx,
            ))
    }

    /// The buttons of the card of a step.
    fn setup_step_actions(
        drawn: &Drawn<'_>,
        step: Step,
        view: StepView,
        services: &[Choice],
        cx: &Context<Self>,
    ) -> Div {
        let run = drawn.run();
        let acts = view.standing == Standing::Open;
        let url = (run.mode == Mode::GuideBrowser)
            .then(|| console::step_url(step, services, run.project_id.as_deref()))
            .flatten()
            .map(|url| console::as_account(&url, run.account.as_deref()));
        let open = url.map(|url| {
            drawn
                .button(
                    "open",
                    tr("Open in browser"),
                    move |_, _, cx| cx.open_url(&url),
                    cx,
                )
                .icon(IconName::ExternalLink)
                .when(!acts, |button| button.disabled(true))
        });
        let answer = |key: &str, label: &'static str, what: &str| {
            let values = vec![what.to_owned(), step.name().to_owned()];
            drawn
                .answers(key, label, Asked::Step, values, cx)
                .when(!acts, |button| button.disabled(true))
        };
        let done = answer("done", tr("Done"), "done");
        let take_over = view
            .take_over
            .then(|| answer("take-over", tr("Take over from here"), "take-over").link());
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(div().flex().gap_2().children(open).child(done))
            .children(take_over)
    }

    fn setup_step(drawn: &Drawn<'_>, step: Step, cx: &Context<Self>) -> Div {
        let run = drawn.run();
        let view = cards::step_view(run, step, drawn.newest);
        let trailing = (view.watching && !drawn.busy()).then(|| tr("Watching the page").to_owned());
        let services = run.services.clone().unwrap_or_default();
        let notes = setup_notes(step_notes(step, run.kind));
        let actions = matches!(view.standing, Standing::Open | Standing::Stale)
            .then(|| Self::setup_step_actions(drawn, step, view, &services, cx));
        let links = (matches!(view.standing, Standing::Open | Standing::Stale)
            && step == Step::Links)
            .then(|| Self::setup_links(drawn, cx));
        let heading = trf(
            "Your turn · {} of {}",
            &[&view.number.to_string(), &view.total.to_string()],
        );
        let card = div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .p_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_between()
                    .child(small(heading, cx))
                    .children(trailing.map(|trailing| small(trailing, cx))),
            )
            .child(title(step_title(step, &services)))
            .children(
                run.steps
                    .get(&step)
                    .and_then(|state| state.note.clone())
                    .map(|note| small(note, cx)),
            )
            .children(
                (view.standing == Standing::Stale)
                    .then(|| small(tr("Continued further down."), cx)),
            )
            .children(notes)
            .children(links)
            .children(actions);
        let said = match view.standing {
            Standing::Done => Some(tr("✓ Done").to_owned()),
            Standing::HandedBack => Some(trf("✓ {} takes over from here", &[&drawn.bot.name])),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(card)
            .children(said.map(|said| receipt(said, cx)))
    }

    /// What is shown while Google's page waits.
    fn setup_waiting(drawn: &Drawn<'_>, signing: &SigningIn, cx: &Context<Self>) -> Div {
        let again = signing.page.clone();
        let run = drawn.run().id.clone();
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(tr("Finish connecting Google in your browser."))
            .child(small(tr("Pick your account and click Allow."), cx))
            .children(again.map(|page| {
                drawn
                    .button(
                        "open-again",
                        tr("Open again"),
                        move |_, _, cx| cx.open_url(&page),
                        cx,
                    )
                    .link()
                    .xsmall()
            }))
            .child(
                Button::new(SharedString::from(format!("setup-{}-cancel", drawn.id)))
                    .outline()
                    .small()
                    .label(tr("Cancel"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cancel_setup_sign_in(&run, cx);
                    })),
            )
    }

    fn setup_connect(&self, drawn: &Drawn<'_>, cx: &Context<Self>) -> Div {
        let run = drawn.run();
        let done = run.status(Step::Connect) == Status::Done;
        let open = !done && run.running();
        let picking = drawn
            .ui
            .and_then(|ui| ui.chosen.as_ref())
            .filter(|_| drawn.newest && open);
        let stuck = self.setup_blocker(drawn).filter(Blocker::of_connect);
        let signing = drawn.ui.and_then(|ui| ui.signing.as_ref());
        let intro = picking.is_none().then(|| {
            let heading = run.account.as_ref().map_or_else(
                || tr("Sign in to connect").to_owned(),
                |email| trf("Sign in to connect {}", &[email]),
            );
            let warning = (open && run.kind != Some(Kind::Work)).then(|| {
                small(
                    tr("Google will show a warning because this app is yours and brand new. Choose Advanced, then Go to orcxide, and tick every box on the next screen."),
                    cx,
                )
            });
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(title(heading))
                .child(small(
                    tr("Your browser opens Google’s sign-in. Your Google sign-in stays on this computer."),
                    cx,
                ))
                .children(warning)
        });
        let failed = drawn
            .ui
            .and_then(|ui| ui.failed.clone())
            .filter(|_| stuck.is_none())
            .map(|why| small(why, cx).text_color(cx.theme().danger));
        let action = if !drawn.newest {
            (stuck.is_some() || open).then(|| small(tr("Continued further down."), cx))
        } else if let Some(signing) = signing {
            Some(Self::setup_waiting(drawn, signing, cx))
        } else if let Some(chosen) = picking {
            Some(Self::setup_accounts(drawn, chosen, cx))
        } else if let Some(found) = &stuck {
            Some(Self::google_setup_panel(drawn, found, cx))
        } else if open {
            let (folder, run) = (drawn.bot.folder.clone(), run.id.clone());
            Some(
                div().child(
                    drawn
                        .button(
                            "sign-in",
                            tr("Sign in to Google"),
                            move |this, _, cx| {
                                this.setup_sign_in(&folder, &run, None, Then::Pick, cx);
                            },
                            cx,
                        )
                        .primary(),
                ),
            )
        } else {
            None
        };
        let card = frame("Connect Google", Some(owner_step(3)), cx)
            .children(intro)
            .children(failed)
            .children(action);
        let said = done.then(|| {
            let said = run.account.as_ref().map_or_else(
                || tr("✓ Signed in").to_owned(),
                |email| trf("✓ Signed in as {}", &[email]),
            );
            receipt(said, cx)
        });
        div().flex().flex_col().gap_1().child(card).children(said)
    }

    /// The sign-in's last step: which accounts the bot may use, then Add tells the bot it's done.
    fn setup_accounts(drawn: &Drawn<'_>, chosen: &[String], cx: &Context<Self>) -> Div {
        let boxes = drawn
            .read
            .google
            .accounts
            .iter()
            .enumerate()
            .map(|(at, account)| {
                let (run, email) = (drawn.run().id.clone(), account.email.clone());
                let chosen = chosen.to_vec();
                let id = format!("setup-{}-use-{at}", drawn.id);
                Checkbox::new(SharedString::from(id))
                    .checked(chosen.contains(&email))
                    .label(email.clone())
                    .on_click(cx.listener(move |this, ticked: &bool, _, cx| {
                        let mut chosen = chosen.clone();
                        chosen.retain(|one| *one != email);
                        chosen.extend(ticked.then(|| email.clone()));
                        this.bots.setups.ui.entry(run.clone()).or_default().chosen = Some(chosen);
                        cx.notify();
                    }))
            });
        let (folder, run) = (drawn.bot.folder.clone(), drawn.run().id.clone());
        let empty = chosen.is_empty();
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(title(trf("Accounts {} can use", &[&drawn.bot.name])))
            .children(boxes)
            .child(
                drawn
                    .button(
                        "add",
                        tr("Add"),
                        move |this, _, cx| this.add_setup_accounts(&folder, &run, cx),
                        cx,
                    )
                    .primary()
                    .when(empty, |button| button.disabled(true)),
            )
    }

    fn setup_connected(drawn: &Drawn<'_>, cx: &Context<Self>) -> Div {
        let run = drawn.run();
        let google = &drawn.read.google;
        let account: Option<&Account> = google
            .accounts
            .iter()
            .find(|one| Some(&one.email) == run.account.as_ref())
            .or_else(|| google.accounts.first());
        let chosen = run.services.clone().unwrap_or_default();
        let ready: Vec<Choice> = account.map_or_else(
            || chosen.clone(),
            |account| {
                Choice::ALL
                    .into_iter()
                    .filter(|&choice| {
                        blocker::services_of(choice).iter().all(|service| {
                            account
                                .services
                                .iter()
                                .any(|r| r.service == *service && r.state == State::Ready)
                        })
                    })
                    .collect()
            },
        );
        let can = (!ready.is_empty())
            .then(|| div().child(trf("{} can use {}.", &[&drawn.bot.name, &listed(&ready)])));
        // One line for each choice that needs something, with what mends it.
        let problems = account.into_iter().flat_map(|account| {
            Choice::ALL.into_iter().filter_map(move |choice| {
                let of = blocker::services_of(choice);
                let found = account
                    .services
                    .iter()
                    .find(|r| of.contains(&r.service) && r.state != State::Ready)?;
                Some(Self::setup_problem(drawn, account, choice, found, cx))
            })
        });
        let waiting = drawn
            .ui
            .and_then(|ui| ui.signing.as_ref())
            .map(|signing| Self::setup_waiting(drawn, signing, cx));
        let add = account.map(|account| {
            let email = account.email.clone();
            drawn
                .button(
                    "add-service",
                    tr("Add a service"),
                    move |this, window, cx| this.add_google_service(email.clone(), window, cx),
                    cx,
                )
                .link()
                .xsmall()
        });
        let share = google
            .client
            .clone()
            .filter(|_| run.kind == Some(Kind::Work))
            .map(|client| {
                drawn
                    .button(
                        "share",
                        tr("Share setup"),
                        move |_, window, cx| Self::share_google_app(&client, window, cx),
                        cx,
                    )
                    .link()
                    .xsmall()
            });
        frame("Google connected", None, cx)
            .children(
                account
                    .map(|account| account.email.clone())
                    .or_else(|| run.account.clone())
                    .map(title),
            )
            .children(can)
            .children(problems)
            .children(waiting)
            .child(div().flex().gap_2().children(add).children(share))
    }

    /// "Add a service" of the connected card: the account's on the page of Google.
    fn add_google_service(&mut self, email: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_at(Section::Bots, window, cx);
        self.settings.google.add_service(email);
        cx.notify();
    }

    /// A service of the connected card that needs something.
    fn setup_problem(
        drawn: &Drawn<'_>,
        account: &Account,
        choice: Choice,
        found: &Readiness,
        cx: &Context<Self>,
    ) -> Div {
        let name = choice.name();
        let email = account.email.clone();
        let (said, fix) = match found.state {
            State::NeedsPermission => {
                let (folder, run) = (drawn.bot.folder.clone(), drawn.run().id.clone());
                let fix = drawn.button(
                    &format!("allow-{name}"),
                    tr("Allow again"),
                    move |this, _, cx| {
                        let email = Some(email.clone());
                        this.setup_sign_in(&folder, &run, email, Then::Nothing, cx);
                    },
                    cx,
                );
                (tr("Not allowed"), Some(fix))
            }
            State::ApiDisabled => {
                let fix = found.enable_url.clone().map(|url| {
                    drawn.button(
                        &format!("turn-on-{name}"),
                        tr("Turn on"),
                        move |_, _, cx| cx.open_url(&url),
                        cx,
                    )
                });
                (tr("Turned off in Google Cloud"), fix)
            }
            State::BlockedByAdmin => {
                let text = trf(
                    "Please mark this Google app as Trusted in the Admin console (Security › API controls › Manage third-party app access): {}",
                    &[&account.client_id],
                );
                let fix = drawn.button(
                    &format!("admin-{name}"),
                    tr("Copy for your admin"),
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    },
                    cx,
                );
                (tr("Blocked by your admin"), Some(fix))
            }
            State::Ready | State::Error => {
                let (folder, run) = (drawn.bot.folder.clone(), drawn.run().id.clone());
                let fix = drawn.button(
                    &format!("check-{name}"),
                    tr("Check again"),
                    move |this, _, cx| this.recheck_connected(&folder, &run, email.clone(), cx),
                    cx,
                );
                (tr("Couldn’t be checked"), Some(fix))
            }
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(small(format!("{} · {said}", choice_words(choice)), cx))
            .children(fix.map(|fix| fix.link().xsmall()))
    }

    fn recheck_connected(&self, folder: &str, id: &str, email: String, cx: &Context<Self>) {
        let Ok((host, ..)) = self.setup_of(folder, id) else {
            return;
        };
        let checking = cx.background_spawn(async move { host.recheck(&email) });
        cx.spawn(async move |this, cx| {
            let checked = checking.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(why) = checked {
                    this.sidebar.report(why);
                }
                this.bots.setups.read_at = None;
                this.read_setups(cx);
            });
        })
        .detach();
    }

    /// The runs of the chats that show one, read again when it is time.
    pub(super) fn follow_setups(&mut self, cx: &Context<Self>) {
        let due = self
            .bots
            .setups
            .read_at
            .is_none_or(|at| at.elapsed() >= READ_AGAIN);
        if due {
            self.read_setups(cx);
        }
    }

    /// Read the runs and Google aside: the keyring can be slow.
    pub(super) fn read_setups(&mut self, cx: &Context<Self>) {
        let is_setup = |card: &ChatCard| matches!(card.card, CardKind::GoogleSetup { .. });
        let bots: Vec<Bot> = self
            .bots
            .list
            .iter()
            .filter(|bot| {
                let cards = self.bots.cards.get(&bot.folder);
                cards.is_some_and(|cards| cards.iter().any(is_setup))
            })
            .cloned()
            .collect();
        if bots.is_empty() || self.bots.setups.reading {
            return;
        }
        let Ok(host) = self.settings.google.host() else {
            return;
        };
        self.bots.setups.reading = true;
        self.bots.setups.read_at = Some(Instant::now());
        let downloads = self.bots.setups.downloads();
        let mut seen = std::mem::take(&mut self.bots.setups.seen);
        let reading = cx.background_spawn(async move {
            let found = read(&host, &bots);
            let runs: Vec<Run> = found.values().map(|read| read.run.clone()).collect();
            let keys = downloads.map(|dir| key::take(&host, &dir, &runs, &mut seen));
            (found, keys.unwrap_or_default(), seen)
        });
        cx.spawn(async move |this, cx| {
            let (found, keys, seen) = reading.await;
            // Fails only when the window is gone.
            let _ = this.update(cx, |this, cx| {
                this.bots.setups.reading = false;
                this.bots.setups.read = found;
                this.bots.setups.seen = seen;
                for event in keys {
                    this.take_key_event(event, cx);
                }
                // A card that was written meanwhile, as for a run that finished by itself.
                this.read_cards();
                cx.notify();
            });
        })
        .detach();
    }

    /// What came of a key that was downloaded.
    fn take_key_event(&mut self, event: key::Event, cx: &mut Context<Self>) {
        let key::Event { bot, run, outcome } = event;
        match outcome {
            key::Outcome::Arrived => {
                self.settings.google.changed();
                let values = vec!["done".to_owned(), "client".to_owned()];
                self.answer_setup(&bot, &run, Asked::Step, values, cx);
            }
            key::Outcome::Refused(reason) => {
                let Ok((host, bot, _)) = self.setup_of(&bot, &run) else {
                    return;
                };
                let change = Change::KeyMissed {
                    reason: Some(reason.clone()),
                };
                if self.apply_setup(&host, &bot, &change, cx).is_some() {
                    let words = cards::key_refused_words(&reason);
                    self.tell_setup(&bot, &words, None, cx);
                }
            }
            key::Outcome::Shown(why) => {
                self.bots.setups.ui.entry(run).or_default().failed = Some(why);
                cx.notify();
            }
        }
    }

    /// The bot of `folder` with the run `id`, as long as that is still its run.
    fn setup_of(&self, folder: &str, id: &str) -> Result<(Host, Bot, Run), String> {
        let host = self.settings.google.host()?;
        let bot = self.bots.list.iter().find(|bot| bot.folder == folder);
        let bot = bot.cloned().ok_or_else(|| tr(CHANGED).to_owned())?;
        let run = host.store.setup_run(folder)?.filter(|run| run.id == id);
        let run = run.ok_or_else(|| tr(CHANGED).to_owned())?;
        Ok((host, bot, run))
    }

    /// Change the run as the owner, and write the cards that it calls for.
    fn apply_setup(
        &mut self,
        host: &Host,
        bot: &Bot,
        change: &Change,
        cx: &mut Context<Self>,
    ) -> Option<Vec<Shown>> {
        let now = crate::google::now();
        let changed = host
            .store
            .change_setup_run(&bot.folder, By::User, change, now)
            .map_err(|refused| refused.message)
            .and_then(|(before, after)| {
                cards::write(&host.store, &bot.home, None, before.as_ref(), &after)
            });
        let due = match changed {
            Ok(due) => Some(due),
            Err(why) => {
                self.sidebar.report(why);
                None
            }
        };
        self.read_cards();
        self.bots.setups.read_at = None;
        self.read_setups(cx);
        cx.notify();
        due
    }

    /// Type `words` to the bot, now or once its Home Chat takes them.
    fn tell_setup(
        &mut self,
        bot: &Bot,
        words: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = ChatResults::new(&bot.home).owe("google-setup", words) {
            self.sidebar.report(error.to_string());
        }
        if let Some(window) = window {
            self.follow_results(window, cx);
        }
    }

    /// Record an answer of a card and tell the bot, without a message of the owner's in the chat view.
    pub(super) fn answer_setup(
        &mut self,
        folder: &str,
        id: &str,
        asked: Asked,
        values: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let (host, bot, run) = match self.setup_of(folder, id) {
            Ok(found) => found,
            Err(why) => {
                self.sidebar.report(why);
                cx.notify();
                return;
            }
        };
        let client_done = asked == Asked::Step
            && values.first().is_some_and(|v| v == "done")
            && values.get(1).is_some_and(|v| v == "client");
        // Done on the key step in the person's own browser saves a key that is already downloaded first.
        if client_done
            && run.awaits_key()
            && run.mode == Mode::GuideBrowser
            && let Some(text) = self
                .bots
                .setups
                .downloads()
                .and_then(|dir| key::newer(&host, &dir, &run))
            && let Err(why) = host.import_client(&text)
        {
            self.sidebar.report(why);
        }
        // Done on the key step without the key: the card offers the recovery instead.
        if client_done
            && run.running()
            && host
                .setup_view()
                .is_ok_and(|google| blocker::key_blocker(&run, &google).is_some())
        {
            if run.key_missed.is_none() {
                self.apply_setup(&host, &bot, &Change::KeyMissed { reason: None }, cx);
            }
            return;
        }
        if let Some(ui) = self.bots.setups.ui.get_mut(id) {
            ui.reopened.retain(|one| *one != asked);
            ui.failed = None;
        }
        let words = cards::answered_words(asked, &values);
        let change = Change::Answer {
            card: asked,
            values,
        };
        let Some(due) = self.apply_setup(&host, &bot, &change, cx) else {
            return;
        };
        // The bot waits for the services card that was just written.
        if !due.contains(&Shown::Services) {
            self.tell_setup(&bot, &words, None, cx);
        }
    }

    fn stop_setup(&mut self, folder: &str, id: &str, cx: &mut Context<Self>) {
        match self.setup_of(folder, id) {
            Ok((host, bot, _)) => {
                self.apply_setup(&host, &bot, &Change::Cancel, cx);
            }
            Err(why) => self.sidebar.report(why),
        }
    }

    /// Start a setup of Google for `bot` as its owner, from `from`.
    pub(super) fn start_google_setup(
        &mut self,
        bot: &Bot,
        from: &'static str,
        new_app: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = match self.settings.google.host() {
            Ok(host) => host,
            Err(why) => {
                self.sidebar.report(why);
                cx.notify();
                return;
            }
        };
        // The cards go to the Home Chat, which is started when there is none.
        self.open_home_chat(bot, window, cx);
        let change = Change::Start {
            mode: None,
            page: None,
            new_app,
        };
        if self.apply_setup(&host, bot, &change, cx).is_none() {
            return;
        }
        let words = cards::started_words(from, new_app);
        self.tell_setup(bot, &words, Some(window), cx);
    }

    /// Take the file of a Google app for a setup: the team's on the path card, or the setup's own key.
    fn import_setup_file(
        folder: &str,
        id: &str,
        path_card: bool,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Open").into()),
        });
        let (folder, id) = (folder.to_owned(), id.to_owned());
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(file) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.take_setup_file(&folder, &id, path_card, file, cx);
            });
        })
        .detach();
    }

    pub(super) fn take_setup_file(
        &mut self,
        folder: &str,
        id: &str,
        path_card: bool,
        file: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let taken = self.setup_of(folder, id).and_then(|(host, _, run)| {
            let text = std::fs::read_to_string(file).map_err(|error| error.to_string())?;
            host.import_client(&text)?;
            Ok(run)
        });
        match taken {
            Ok(run) => {
                let (asked, values) = if path_card {
                    (Asked::Path, vec!["import".to_owned()])
                } else if run.status(Step::Client).finished() {
                    (Asked::Step, vec!["resume".to_owned()])
                } else {
                    (Asked::Step, vec!["done".to_owned(), "client".to_owned()])
                };
                self.answer_setup(folder, id, asked, values, cx);
            }
            Err(why) => {
                self.bots.setups.ui.entry(id.to_owned()).or_default().failed = Some(why);
                cx.notify();
            }
        }
    }

    fn cancel_setup_sign_in(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(ui) = self.bots.setups.ui.get_mut(id)
            && let Some(signing) = ui.signing.take()
        {
            signing.cancelled.store(true, Ordering::Relaxed);
            ui.busy = false;
        }
        cx.notify();
    }

    /// Sign in with the setup's app, as `account` when one is named, for the services of the run.
    fn setup_sign_in(
        &mut self,
        folder: &str,
        id: &str,
        account: Option<String>,
        then: Then,
        cx: &mut Context<Self>,
    ) {
        let (host, _, run) = match self.setup_of(folder, id) {
            Ok(found) => found,
            Err(why) => {
                self.sidebar.report(why);
                cx.notify();
                return;
            }
        };
        let account = account.or_else(|| run.account.clone());
        let choices = run.services.filter(|s| !s.is_empty());
        let choices = choices.unwrap_or_else(|| vec![Choice::Gmail]);
        let cancelled = Arc::new(AtomicBool::new(false));
        let ui = self.bots.setups.ui.entry(id.to_owned()).or_default();
        ui.busy = true;
        ui.failed = None;
        ui.signing = Some(SigningIn {
            page: None,
            cancelled: cancelled.clone(),
        });
        let (tell, told) = async_channel::unbounded();
        let stop = cancelled.clone();
        // It waits for a person, so it has a thread of its own.
        std::thread::spawn(move || {
            let done = host
                .sign_in(account.as_deref(), Some(&choices))
                .and_then(|mut signing| {
                    signing.cancelled = stop;
                    // Nobody is left to tell when the window is gone.
                    let _ = tell.send_blocking(Ok(signing.page.clone()));
                    // Nothing is pasted here: the browser of this computer comes back to it.
                    let (_pasted, lines) = std::sync::mpsc::channel();
                    signing.finish(&lines, &mut |_| {})
                });
            let _ = tell.send_blocking(Err(done.map(Box::new)));
        });
        let (folder, id) = (folder.to_owned(), id.to_owned());
        cx.spawn(async move |this, cx| {
            while let Ok(heard) = told.recv().await {
                let heard: Result<String, Result<Box<Account>, String>> = heard;
                // A sign-in that was cancelled says nothing more.
                if cancelled.load(Ordering::Relaxed) {
                    return;
                }
                let _ = this.update(cx, |this, cx| {
                    let ui = this.bots.setups.ui.entry(id.clone()).or_default();
                    match heard {
                        Ok(page) => {
                            if !cfg!(test) {
                                cx.open_url(&page);
                            }
                            if let Some(signing) = &mut ui.signing {
                                signing.page = Some(page);
                            }
                        }
                        Err(done) => {
                            ui.busy = false;
                            ui.signing = None;
                            match done {
                                Err(why) => ui.failed = Some(why),
                                Ok(account) => {
                                    this.signed_in_setup(&folder, &id, &account, &then, cx);
                                }
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn signed_in_setup(
        &mut self,
        folder: &str,
        id: &str,
        account: &Account,
        then: &Then,
        cx: &mut Context<Self>,
    ) {
        self.settings.google.changed();
        self.bots.setups.read_at = None;
        match then {
            Then::Pick => {
                let ui = self.bots.setups.ui.entry(id.to_owned()).or_default();
                ui.chosen = Some(vec![account.email.clone()]);
                self.read_setups(cx);
            }
            Then::Resume => {
                self.answer_setup(folder, id, Asked::Step, vec!["resume".to_owned()], cx);
            }
            Then::Nothing => self.read_setups(cx),
        }
    }

    fn add_setup_accounts(&mut self, folder: &str, id: &str, cx: &mut Context<Self>) {
        let chosen = self.bots.setups.ui.get(id).and_then(|ui| ui.chosen.clone());
        let Some(chosen) = chosen.filter(|chosen| !chosen.is_empty()) else {
            return;
        };
        let saved = self.setup_of(folder, id).and_then(|(host, bot, _)| {
            let all = host.store.accounts()?.len();
            let accounts = (chosen.len() < all).then_some(chosen);
            host.store.set_bot(&bot.folder, Some(Access { accounts }))
        });
        match saved {
            Ok(()) => {
                let values = vec!["done".to_owned(), "connect".to_owned()];
                self.answer_setup(folder, id, Asked::Step, values, cx);
            }
            Err(why) => {
                self.sidebar.report(why);
                cx.notify();
            }
        }
    }

    fn press_blocker(
        &mut self,
        folder: &str,
        id: &str,
        action: &Action,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let answer = |values: &[&str]| values.iter().map(|&v| v.to_owned()).collect::<Vec<_>>();
        let found = self.setup_of(folder, id);
        let (host, bot, run) = match found {
            Ok(found) => found,
            Err(why) => {
                self.sidebar.report(why);
                cx.notify();
                return;
            }
        };
        let (asked, values) = match action {
            Action::MakeNewKey => (Asked::Step, answer(&["redo", "client"])),
            Action::ContinueWithout(services) => {
                let left = run.services.unwrap_or_default().into_iter();
                let left = left.filter(|choice| !services.contains(choice));
                (Asked::Services, left.map(|c| c.name().to_owned()).collect())
            }
            Action::KeepAccount(email) => (Asked::Account, vec![email.clone()]),
            Action::Continue => (Asked::Step, answer(&["resume"])),
            Action::StartOver => (Asked::Step, answer(&["start-over"])),
            Action::LetMe(step) => (Asked::Step, answer(&["let-me", step.name()])),
            Action::Done(step) => (Asked::Step, answer(&["done", step.name()])),
            Action::ImportKey => return Self::import_setup_file(folder, id, false, window, cx),
            Action::Allow(_) => return self.setup_sign_in(folder, id, None, Then::Resume, cx),
            Action::SignInAgain(email) => {
                return self.setup_sign_in(folder, id, email.clone(), Then::Resume, cx);
            }
            Action::TurnOn(services) => {
                // An imported app names no project or account on the run; its key and sign-in do.
                let google = host.setup_view().unwrap_or_default();
                let project = run.project_id;
                let project = project.or_else(|| google.client.and_then(|c| c.project_id));
                let email = blocker::account_of(
                    &host
                        .store
                        .setup_run(folder)
                        .ok()
                        .flatten()
                        .unwrap_or_default(),
                    &google.accounts,
                )
                .map(|a| a.email.clone());
                let url = console::enable_apis_url(services, project.as_deref());
                cx.open_url(&console::as_account(&url, email.as_deref()));
                return;
            }
            Action::CopyForAdmin => {
                if let Ok(Some(client)) = host.store.client() {
                    let text = trf(
                        "Please mark this Google app as Trusted in the Admin console (Security › API controls › Manage third-party app access): {}",
                        &[&client.id],
                    );
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                return;
            }
            Action::CheckAgain => return self.check_setup_again(&bot, id, cx),
        };
        self.answer_setup(folder, id, asked, values, cx);
    }

    /// Ask Google again; once it answers, the bot hears and runs done again.
    fn check_setup_again(&mut self, bot: &Bot, id: &str, cx: &mut Context<Self>) {
        let Ok(host) = self.settings.google.host() else {
            return;
        };
        self.bots.setups.ui.entry(id.to_owned()).or_default().busy = true;
        let checking = cx.background_spawn(async move { host.checked_setup_view().map(drop) });
        let (folder, id) = (bot.folder.clone(), id.to_owned());
        cx.spawn(async move |this, cx| {
            let checked = checking.await;
            let _ = this.update(cx, |this, cx| {
                let ui = this.bots.setups.ui.entry(id.clone()).or_default();
                ui.busy = false;
                match checked {
                    Ok(()) => {
                        let values = vec!["resume".to_owned()];
                        this.answer_setup(&folder, &id, Asked::Step, values, cx);
                    }
                    Err(why) => ui.failed = Some(why),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// The run and Google of each bot, after what a working sign-in shows finished was recorded and the waiting card was
/// brought to the Home Chat.
fn read(host: &Host, bots: &[Bot]) -> HashMap<String, Read> {
    let Ok(google) = host.setup_view() else {
        return HashMap::new();
    };
    bots.iter()
        .filter_map(|bot| {
            let run = host.store.setup_run(&bot.folder).ok().flatten()?;
            let run = cards::reconcile(&host.store, &bot.home, &run, &google);
            if let Err(error) = cards::restore(&host.store, &bot.home, None, &run, false) {
                eprintln!("orcxide: the setup cards of {}: {error}", bot.name);
            }
            // What was just written is named as the newest.
            let run = host.store.setup_run(&bot.folder).ok().flatten()?;
            let read = Read {
                run,
                google: google.clone(),
            };
            Some((bot.folder.clone(), read))
        })
        .collect()
}
