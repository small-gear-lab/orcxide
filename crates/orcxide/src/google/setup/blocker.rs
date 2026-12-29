// Where a setup is stuck and what the owner can press. Ported from Orca (https://github.com/stablyai/orca), commit
// 7873f6ff7:
//   src/shared/google/google-setup-blocker.ts
//   src/main/google/google-setup-finished-outside.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The cards draw it and `bot google-setup show` prints it, so that the bot names only buttons that exist.

use super::{Run, RunState, Status, Step};
use crate::google::readiness::State;
use crate::google::scopes::{Choice, Service};
use crate::google::store::{Account, Client};

/// How long a bot's step may sit with no turn running before the card offers Continue, in milliseconds.
pub const PAUSED_AFTER: i64 = 30_000;
/// Allow names the services when they fit on a button.
pub const ALLOW_NAMES_UP_TO: usize = 2;

/// The saved app and accounts of this computer.
#[derive(Debug, Clone, Default)]
pub struct View {
    pub client: Option<Client>,
    pub accounts: Vec<Account>,
    /// Google no longer knows the saved app's client.
    pub client_gone: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    MakeNewKey,
    ImportKey,
    /// Sign in again for these services, ticking every box.
    Allow(Vec<Choice>),
    ContinueWithout(Vec<Choice>),
    KeepAccount(String),
    SignInAgain(Option<String>),
    TurnOn(Vec<Choice>),
    CopyForAdmin,
    CheckAgain,
    Continue,
    StartOver,
    LetMe(Step),
    Done(Step),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    Stopped {
        step: Option<Step>,
        reason: Option<String>,
    },
    Paused(Step),
    NeedsUser {
        step: Step,
        note: Option<String>,
    },
    NoKey,
    /// Google no longer knows the saved key.
    KeyGone,
    KeyOtherProject {
        key: String,
        project: String,
    },
    OtherAccount {
        signed_in: String,
        wanted: String,
    },
    SignedOut(String),
    NeedsPermission(Vec<Choice>),
    ApiOff(Vec<Choice>),
    AdminBlocked(Vec<Choice>),
    CheckFailed(Vec<Choice>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocker {
    pub why: Why,
    /// The main action first; at most one quieter one after it.
    pub actions: Vec<Action>,
}

impl Blocker {
    const fn new(why: Why, actions: Vec<Action>) -> Self {
        Self { why, actions }
    }

    /// The key or the account: what the sign-in card shows.
    pub const fn of_connect(&self) -> bool {
        !matches!(
            self.why,
            Why::Stopped { .. } | Why::Paused(_) | Why::NeedsUser { .. }
        )
    }

    /// One line on what is true now, in the owner's words.
    pub fn line(&self) -> String {
        match &self.why {
            Why::Stopped { reason, .. } => reason.as_ref().map_or_else(
                || "Setup stopped.".to_owned(),
                |reason| format!("Setup stopped: {reason}"),
            ),
            Why::Paused(step) => format!(
                "The setup paused at {}. Everything so far is saved.",
                step.name()
            ),
            Why::NeedsUser { step, note } => note
                .clone()
                .unwrap_or_else(|| format!("Your owner's turn: {}.", step.name())),
            Why::NoKey => "orcxide needs the app's key first.".to_owned(),
            Why::KeyGone => {
                "This app's key no longer works: it was removed in Google Cloud.".to_owned()
            }
            Why::KeyOtherProject { key, project } => {
                format!("The saved key is for project {key}, not {project}.")
            }
            Why::OtherAccount { signed_in, wanted } => {
                format!("Your owner signed in as {signed_in}; this setup was for {wanted}.")
            }
            Why::SignedOut(email) => format!("The sign-in for {email} ended."),
            Why::NeedsPermission(services) => format!(
                "Almost there: allow {}. Google shows a box for each one; tick them all.",
                words(services)
            ),
            Why::ApiOff(services) => {
                format!("{} is turned off in Google Cloud.", words(services))
            }
            Why::AdminBlocked(services) => {
                format!("The company's Google admin blocked {}.", words(services))
            }
            Why::CheckFailed(services) => format!("orcxide couldn't check {}.", words(services)),
        }
    }

    pub fn actions_line(&self) -> String {
        let labels: Vec<String> = self.actions.iter().map(label).collect();
        labels.join(" · ")
    }
}

const fn choice_words(choice: Choice) -> &'static str {
    match choice {
        Choice::Gmail => "Gmail",
        Choice::Calendar => "Calendar",
        Choice::Files => "Drive, Docs and Sheets",
    }
}

pub fn words(choices: &[Choice]) -> String {
    let words: Vec<&str> = choices.iter().map(|&choice| choice_words(choice)).collect();
    match words.split_last() {
        None => String::new(),
        Some((last, [])) => (*last).to_owned(),
        Some((last, before)) => {
            let comma = if words.len() > 2 { "," } else { "" };
            format!("{}{comma} and {last}", before.join(", "))
        }
    }
}

pub fn label(action: &Action) -> String {
    match action {
        Action::MakeNewKey => "Make a new key".to_owned(),
        Action::ImportKey => "Import a key file".to_owned(),
        Action::Allow(services) if services.len() <= ALLOW_NAMES_UP_TO => {
            format!("Allow {}", words(services))
        }
        Action::Allow(_) | Action::SignInAgain(None) => "Sign in again".to_owned(),
        Action::ContinueWithout(_) => "Continue without them".to_owned(),
        Action::KeepAccount(email) => format!("Keep {email}"),
        Action::SignInAgain(Some(email)) => format!("Sign in as {email}"),
        Action::TurnOn(_) => "Turn on".to_owned(),
        Action::CopyForAdmin => "Copy for your admin".to_owned(),
        Action::CheckAgain => "Check again".to_owned(),
        Action::Continue => "Continue".to_owned(),
        Action::StartOver => "Start over".to_owned(),
        Action::LetMe(_) => "Let me do this one".to_owned(),
        Action::Done(_) => "Done".to_owned(),
    }
}

/// The account that the setup connected: the one it was for, or, as an imported app names none, the latest.
pub fn account_of<'a>(run: &Run, accounts: &'a [Account]) -> Option<&'a Account> {
    run.account.as_ref().map_or_else(
        || accounts.iter().max_by_key(|a| a.connected_at),
        |wanted| {
            accounts
                .iter()
                .find(|a| a.email.eq_ignore_ascii_case(wanted))
        },
    )
}

/// The services that each choice is made of.
pub const fn services_of(choice: Choice) -> &'static [Service] {
    match choice {
        Choice::Gmail => &[Service::Gmail],
        Choice::Calendar => &[Service::Calendar],
        Choice::Files => &[Service::Drive, Service::Docs, Service::Sheets],
    }
}

fn choices_in(run: &Run, account: &Account, state: State) -> Vec<Choice> {
    let chosen = run.services.as_deref().unwrap_or_default().iter().copied();
    chosen
        .filter(|&choice| {
            services_of(choice).iter().any(|service| {
                account
                    .services
                    .iter()
                    .any(|entry| entry.service == *service && entry.state == state)
            })
        })
        .collect()
}

/// Why the saved key is not this setup's, or none when it is.
pub fn key_blocker(run: &Run, google: &View) -> Option<Blocker> {
    let client = google
        .client
        .as_ref()
        .filter(|client| !(run.new_app && client.saved_at < run.started_at));
    let Some(client) = client else {
        return Some(Blocker::new(
            Why::NoKey,
            vec![Action::MakeNewKey, Action::ImportKey],
        ));
    };
    if google.client_gone {
        return Some(Blocker::new(
            Why::KeyGone,
            vec![Action::MakeNewKey, Action::StartOver],
        ));
    }
    match (&client.project_id, &run.project_id) {
        (Some(key), Some(project)) if key != project => Some(Blocker::new(
            Why::KeyOtherProject {
                key: key.clone(),
                project: project.clone(),
            },
            vec![Action::ImportKey, Action::MakeNewKey],
        )),
        _ => None,
    }
}

fn account_blocker(run: &Run, google: &View) -> Option<Blocker> {
    let Some(account) = account_of(run, &google.accounts) else {
        // Signed in, but not as the account that the setup was for.
        let other = google
            .accounts
            .iter()
            .find(|a| a.connected_at >= run.started_at);
        return other.zip(run.account.as_ref()).map(|(other, wanted)| {
            Blocker::new(
                Why::OtherAccount {
                    signed_in: other.email.clone(),
                    wanted: wanted.clone(),
                },
                vec![
                    Action::KeepAccount(other.email.clone()),
                    Action::SignInAgain(Some(wanted.clone())),
                ],
            )
        });
    };
    if account.ended.is_some() {
        return Some(Blocker::new(
            Why::SignedOut(account.email.clone()),
            vec![Action::SignInAgain(Some(account.email.clone()))],
        ));
    }
    let unallowed = choices_in(run, account, State::NeedsPermission);
    if !unallowed.is_empty() {
        let mut actions = vec![Action::Allow(unallowed.clone())];
        // Going on without them needs a chosen service left to use.
        if unallowed.len() < run.services.as_deref().unwrap_or_default().len() {
            actions.push(Action::ContinueWithout(unallowed.clone()));
        }
        return Some(Blocker::new(Why::NeedsPermission(unallowed), actions));
    }
    // Google never says that a switch was flipped or that an admin approved, so each fix comes with Check again.
    let off = choices_in(run, account, State::ApiDisabled);
    if !off.is_empty() {
        let actions = vec![Action::TurnOn(off.clone()), Action::CheckAgain];
        return Some(Blocker::new(Why::ApiOff(off), actions));
    }
    let blocked = choices_in(run, account, State::BlockedByAdmin);
    if !blocked.is_empty() {
        let actions = vec![Action::CopyForAdmin, Action::CheckAgain];
        return Some(Blocker::new(Why::AdminBlocked(blocked), actions));
    }
    let failed = choices_in(run, account, State::Error);
    (!failed.is_empty()).then(|| Blocker::new(Why::CheckFailed(failed), vec![Action::CheckAgain]))
}

/// Where the setup is stuck, or none while it moves. `turn` says whether the bot's chat has a turn running; none when
/// the reader cannot tell.
pub fn blocker(run: &Run, google: Option<&View>, turn: Option<bool>, now: i64) -> Option<Blocker> {
    let current = run.current();
    if run.state == RunState::Failed {
        return Some(Blocker::new(
            Why::Stopped {
                step: current,
                reason: run.last_error.clone(),
            },
            vec![Action::Continue, Action::StartOver],
        ));
    }
    if !run.running() {
        return None;
    }
    // A key is due once client is done, or once it was seen not to arrive.
    if let Some(google) = google
        && (run.status(Step::Client).finished() || run.key_missed.is_some())
    {
        if let Some(found) = key_blocker(run, google) {
            return Some(found);
        }
        if run.status(Step::Connect) == Status::Done
            && let Some(found) = account_blocker(run, google)
        {
            return Some(found);
        }
    }
    if let Some(step) = Step::ALL
        .into_iter()
        .find(|&s| run.status(s) == Status::NeedsUser)
    {
        let note = run.steps.get(&step).and_then(|state| state.note.clone());
        return Some(Blocker::new(
            Why::NeedsUser { step, note },
            vec![Action::Done(step)],
        ));
    }
    let step = current.filter(|&step| {
        turn == Some(false)
            && step != Step::Connect
            && !run.person_does(step)
            && now - run.updated_at >= PAUSED_AFTER
    })?;
    Some(Blocker::new(
        Why::Paused(step),
        vec![Action::Continue, Action::LetMe(step)],
    ))
}

/// Why the bot cannot finish the setup yet, or none when every chosen service is ready.
pub fn done_refusal(run: &Run, google: &View) -> Option<String> {
    if let Some(found) = blocker(run, Some(google), None, run.updated_at) {
        return Some(format!(
            "{} Your owner's card shows: {}.",
            found.line(),
            found.actions_line()
        ));
    }
    match run.current() {
        Some(Step::Connect) => Some(
            "Your owner hasn't signed in with the new app yet. It finishes when they sign in on the Connect Google \
             card."
                .to_owned(),
        ),
        Some(left) => Some(format!("The {} step isn't finished yet.", left.name())),
        None => account_of(run, &google.accounts)
            .is_none()
            .then(|| "No Google account is connected for this setup yet.".to_owned()),
    }
}

/// The steps that a working sign-in shows are finished, once every chosen service is ready: those handed to the person
/// before the key, and connect when the account signed in through this setup's app somewhere else.
pub fn finished_outside(run: &Run, google: &View) -> Vec<Step> {
    let Some(client) = &google.client else {
        return Vec::new();
    };
    if !run.running() || !run.status(Step::Client).finished() {
        return Vec::new();
    }
    let Some(account) = account_of(run, &google.accounts) else {
        return Vec::new();
    };
    let chosen = run.services.as_deref().unwrap_or_default();
    let ready = !chosen.is_empty()
        && account.ended.is_none()
        && key_blocker(run, google).is_none()
        && chosen.iter().all(|&choice| {
            services_of(choice).iter().all(|service| {
                account
                    .services
                    .iter()
                    .any(|entry| entry.service == *service && entry.state == State::Ready)
            })
        });
    let connected = run.status(Step::Connect).finished();
    if !ready || !(connected || account.client_id == client.id) {
        return Vec::new();
    }
    let mut steps: Vec<Step> = Step::ALL
        .into_iter()
        .take_while(|&step| step != Step::Client)
        .filter(|&step| run.status(step) == Status::NeedsUser)
        .collect();
    if !connected {
        steps.push(Step::Connect);
    }
    steps
}
