// Which cards a change of a setup calls for, and the one that waits on the owner. Ported from Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/shared/google/google-setup-card.ts
//   src/shared/google/google-setup-waiting-card.ts
//   src/shared/google/google-setup-card-view.ts
//   src/main/google/google-setup-chat-cards.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Each card is written once, on the change that calls for it; it then draws from the run, so it locks and updates
//! itself. A card written again is a new copy, and only the newest one acts.

use std::path::Path;

use orcxide_core::{CardKind, ChatCards, HomeChat};

use super::blocker::{self, Blocker, View, Why};
use super::runs::{Change, FINISHED_OUTSIDE};
use super::{Asked, By, Mode, Run, RunState, Status, Step};
use crate::google::store::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    /// How to set it up.
    Path,
    Account,
    Services,
    /// The live step list.
    Progress,
    /// One step that the person does.
    Step(Step),
    /// The owner's own sign-in with the new app.
    Connect,
    Connected,
}

impl Card {
    pub fn key(self) -> String {
        match self {
            Self::Path => "path".to_owned(),
            Self::Account => "account".to_owned(),
            Self::Services => "services".to_owned(),
            Self::Progress => "progress".to_owned(),
            Self::Step(step) => format!("step:{}", step.name()),
            Self::Connect => "connect".to_owned(),
            Self::Connected => "connected".to_owned(),
        }
    }

    pub fn of_key(key: &str) -> Option<Self> {
        Some(match key {
            "path" => Self::Path,
            "account" => Self::Account,
            "services" => Self::Services,
            "progress" => Self::Progress,
            "connect" => Self::Connect,
            "connected" => Self::Connected,
            _ => Self::Step(Step::named(key.strip_prefix("step:")?)?),
        })
    }
}

fn path_of(run: &Run) -> Option<&str> {
    let answer = run.answers.get(&Asked::Path)?;
    answer.values.first().map(String::as_str)
}

fn answered(run: &Run, card: Asked) -> bool {
    run.answers.contains_key(&card)
}

/// The cards that `next` calls for and `prev` did not.
pub fn due(prev: Option<&Run>, next: &Run) -> Vec<Card> {
    let Some(before) = prev.filter(|prev| prev.id == next.id) else {
        if !next.running() {
            return Vec::new();
        }
        // Start over keeps the owner's path and services, so it picks up after them.
        return vec![
            if !answered(next, Asked::Path) || next.mode == Mode::Unchosen {
                Card::Path
            } else if answered(next, Asked::Services) {
                Card::Progress
            } else {
                Card::Services
            },
        ];
    };
    match next.state {
        RunState::Done if before.state != RunState::Done => return vec![Card::Connected],
        // A stopped setup gets a fresh progress card at the bottom of the chat, with Continue.
        RunState::Failed if before.state != RunState::Failed => return vec![Card::Progress],
        RunState::Running => {}
        _ => return Vec::new(),
    }
    let mut due = Vec::new();
    let imported = path_of(next) == Some("import");
    if !answered(before, Asked::Path) && answered(next, Asked::Path) && !imported {
        due.push(if answered(next, Asked::Services) {
            Card::Progress
        } else {
            Card::Services
        });
    }
    if !answered(before, Asked::Services)
        && answered(next, Asked::Services)
        && answered(next, Asked::Path)
    {
        due.push(Card::Progress);
    }
    if next.accounts.len() > 1 && before.accounts.is_empty() && !answered(next, Asked::Account) {
        due.push(Card::Account);
    }
    for step in Step::ALL {
        if step != Step::Connect && next.persons_turn(step) && !before.persons_turn(step) {
            due.push(Card::Step(step));
        }
    }
    let client_done = |run: &Run| run.status(Step::Client).finished();
    if client_done(next) && !client_done(before) {
        due.push(Card::Connect);
    }
    // The key went missing: the progress card's Make a new key goes where the owner is looking.
    if next.key_missed.is_some() && before.key_missed.is_none() && !client_done(next) {
        due.push(Card::Progress);
    }
    due
}

/// The card that holds what the owner must press now, or none while the setup isn't waiting on them.
pub fn waiting(run: &Run) -> Option<Card> {
    if !run.running() {
        return None;
    }
    let client_done = run.status(Step::Client).finished();
    // A missed key's buttons are on the progress card, even while the key step is the person's own.
    if run.key_missed.is_some() && !client_done {
        return Some(Card::Progress);
    }
    let handed = Step::ALL
        .into_iter()
        .find(|&step| step != Step::Connect && run.persons_turn(step));
    if matches!(handed, None | Some(Step::Account))
        && !client_done
        && !run.awaits_path()
        && run.account.is_none()
        && !answered(run, Asked::Account)
        && run.accounts.len() > 1
    {
        return Some(Card::Account);
    }
    if let Some(step) = handed {
        return Some(Card::Step(step));
    }
    if client_done {
        return Some(Card::Connect);
    }
    if run.awaits_path() {
        return Some(Card::Path);
    }
    (!answered(run, Asked::Services) && run.card_copies.contains_key("services"))
        .then_some(Card::Services)
}

const KEY_REFUSED: &str = "The key download didn't reach orcxide:";
const STARTED: &str = "Google setup started by your owner";
const STARTED_NEW_APP: &str = "Setup of a new Google app started by your owner";

/// What the bot is told when its owner starts a setup from `from`.
pub fn started_words(from: &str, new_app: bool) -> String {
    let what = if new_app { STARTED_NEW_APP } else { STARTED };
    format!("{what} (from {from}). Run `orcxide bot google-setup show` and carry on from there.")
}

/// What the bot is told when a download from its setup's tab isn't a key orcxide can use.
pub fn key_refused_words(reason: &str) -> String {
    format!("{KEY_REFUSED} {reason}")
}

/// What the bot is told when its owner answers a card.
pub fn answered_words(card: Asked, values: &[String]) -> String {
    format!(
        "Card google-setup/{} answered: {}",
        card.name(),
        values.join(", ")
    )
}

/// Whether the words are those that a card typed to the bot, which the chat view leaves out.
pub fn told_by_a_card(text: &str) -> bool {
    text.starts_with("Card google-setup/")
        || text.starts_with(STARTED)
        || text.starts_with(STARTED_NEW_APP)
        || text.starts_with(KEY_REFUSED)
}

/// The chat that the cards go to: the Home Chat, else the one the change came from.
fn chat_of(home: &Path, from: Option<&Path>) -> Option<std::path::PathBuf> {
    HomeChat::read(home)
        .and_then(|home| home.tab)
        .or_else(|| from.map(Path::to_owned))
}

fn post(store: &Store, home: &Path, chat: &Path, run: &Run, cards: &[Card]) -> Result<(), String> {
    for card in cards {
        let key = card.key();
        let mut copy = 0;
        let marked = store.mark_setup_run(&run.bot, &run.id, |run| {
            let count = run.card_copies.entry(key.clone()).or_default();
            *count += 1;
            copy = *count;
            run.card_chats.insert(key.clone(), chat.to_owned());
        })?;
        if marked.is_none() {
            return Ok(());
        }
        let kind = CardKind::GoogleSetup {
            run: run.id.clone(),
            card: key,
            copy,
        };
        let now = jiff::Timestamp::now().as_second();
        ChatCards::new(home).add(now, chat.to_owned(), kind)?;
    }
    Ok(())
}

/// Write the waiting card again where the chat that holds the cards doesn't have it, as after a new Home Chat. With
/// `bring_forward`, to the bottom of the chat, for what only the owner's press moves.
pub fn restore(
    store: &Store,
    home: &Path,
    from: Option<&Path>,
    run: &Run,
    bring_forward: bool,
) -> Result<(), String> {
    let Some(chat) = chat_of(home, from) else {
        return Ok(());
    };
    let elsewhere = |card: Card| run.card_chats.get(&card.key()) != Some(&chat);
    let written = |card: Card| run.card_copies.contains_key(&card.key());
    let cards = match run.state {
        RunState::Failed if written(Card::Progress) => vec![Card::Progress],
        RunState::Done if written(Card::Connected) => vec![Card::Connected],
        RunState::Running => {
            let needs_services = path_of(run).is_some_and(|path| path != "import")
                && !answered(run, Asked::Services);
            let waiting = waiting(run).unwrap_or(if needs_services {
                Card::Services
            } else {
                Card::Progress
            });
            let mut cards = vec![waiting];
            // Stop lives on the progress card even when a separate step needs an answer.
            if waiting != Card::Progress && written(Card::Progress) {
                cards.insert(0, Card::Progress);
            }
            let missing: Vec<Card> = cards
                .into_iter()
                .filter(|&card| bring_forward && card == waiting || elsewhere(card))
                .collect();
            return post(store, home, &chat, run, &missing);
        }
        _ => return Ok(()),
    };
    let missing: Vec<Card> = cards.into_iter().filter(|&card| elsewhere(card)).collect();
    post(store, home, &chat, run, &missing)
}

/// Write the cards that the change from `prev` to `next` calls for.
pub fn write(
    store: &Store,
    home: &Path,
    from: Option<&Path>,
    prev: Option<&Run>,
    next: &Run,
) -> Result<Vec<Card>, String> {
    let due = due(prev, next);
    if due.is_empty() {
        restore(store, home, from, next, false)?;
    } else if let Some(chat) = chat_of(home, from) {
        post(store, home, &chat, next, &due)?;
    }
    Ok(due)
}

/// A working sign-in that shows the last steps finished is recorded, and finishes a run with nothing left.
pub fn reconcile(store: &Store, home: &Path, run: &Run, google: &View) -> Run {
    let apply = |change: &Change| {
        let (before, after) = store
            .change_setup_run(&run.bot, By::User, change, crate::google::now())
            .ok()?;
        if let Err(error) = write(store, home, None, before.as_ref(), &after) {
            eprintln!("orcxide: the setup cards: {error}");
        }
        Some(after)
    };
    let steps = blocker::finished_outside(run, google);
    let marked = if steps.is_empty() {
        None
    } else {
        apply(&Change::FinishedOutside { steps })
    };
    let marked = marked.unwrap_or_else(|| run.clone());
    let outside = marked
        .steps
        .values()
        .any(|state| state.note.as_deref() == Some(FINISHED_OUTSIDE));
    if !marked.running() || !outside || blocker::done_refusal(&marked, google).is_some() {
        return marked;
    }
    apply(&Change::Done).unwrap_or(marked)
}

/// The live step list: only the newest copy in the chat shows buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    /// Every step not skipped.
    pub steps: Vec<Step>,
    pub state: Option<&'static str>,
    pub stop: bool,
    /// One signed-in account is used without asking; this switches it before the bot starts in Google Cloud.
    pub switch_account: bool,
    /// The step the bot is doing, which the owner may take.
    pub let_me: Option<Step>,
    /// Where it's stuck, when this card is the one to say so.
    pub panel: Option<Blocker>,
    /// A key orcxide may have missed, which the owner imports by hand.
    pub key_import: bool,
}

fn shown_steps(run: &Run) -> Vec<Step> {
    Step::ALL
        .into_iter()
        .filter(|&step| run.status(step) != Status::Skipped)
        .collect()
}

/// A step's status as the list shows it: a stopped run waits on nobody.
pub fn shown_status(run: &Run, step: Step) -> Status {
    match run.status(step) {
        Status::Active | Status::NeedsUser if run.state == RunState::Cancelled => Status::Pending,
        status => status,
    }
}

pub fn progress(run: &Run, found: Option<Blocker>, newest: bool) -> Progress {
    let panel = found.filter(|found| {
        newest
            && (matches!(found.why, Why::Stopped { .. } | Why::Paused(_))
                || run.awaits_key() && found.of_connect())
    });
    let current = run.current();
    let steps = shown_steps(run);
    // The sign-in at the end is always the owner's, on its own card.
    let waiting =
        current == Some(Step::Connect) || steps.iter().any(|&s| run.status(s) == Status::NeedsUser);
    let state = match run.state {
        RunState::Done => Some("Done"),
        RunState::Cancelled => Some("Stopped"),
        _ if waiting => Some("Waiting for you"),
        RunState::Running => Some("Working"),
        RunState::Failed => None,
    };
    let let_me = current.filter(|&step| {
        newest
            && run.running()
            && step != Step::Connect
            && run.status(step) != Status::NeedsUser
            && !run.person_does(step)
    });
    Progress {
        steps,
        state,
        stop: newest && run.running(),
        switch_account: newest
            && run.status(Step::Account) == Status::Done
            && run.accounts.len() <= 1
            && run.running()
            && run.status(Step::Project) == Status::Pending,
        let_me,
        key_import: newest
            && panel.is_none()
            && run.awaits_key()
            && matches!(run.status(Step::Client), Status::Active | Status::NeedsUser),
        panel,
    }
}

/// How the card of a step that the person does stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Done and Take over act.
    Open,
    /// Open, but a newer copy of the card is further down.
    Stale,
    /// Open, but the run ended or stopped: its buttons go.
    Ended,
    /// The bot took it back.
    HandedBack,
    Done,
}

/// What the card of a step that the person does shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepView {
    /// Its place among the shown steps, from 1.
    pub number: usize,
    pub total: usize,
    pub standing: Standing,
    /// The policy box is the person's own tick; Take over can't do it for them.
    pub take_over: bool,
    /// In Guide me here the bot reads the page the person clicks in.
    pub watching: bool,
}

pub fn step_view(run: &Run, step: Step, newest: bool) -> StepView {
    let status = run.status(step);
    let standing = if status.finished() {
        Standing::Done
    } else if status != Status::NeedsUser && !run.person_does(step) {
        Standing::HandedBack
    } else if !run.running() {
        Standing::Ended
    } else if newest {
        Standing::Open
    } else {
        Standing::Stale
    };
    let shown = shown_steps(run);
    StepView {
        number: shown.iter().position(|&s| s == step).map_or(0, |at| at + 1),
        total: shown.len(),
        standing,
        take_over: step != Step::Branding,
        watching: standing == Standing::Open
            && run.mode == Mode::GuideHere
            && status == Status::Active,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::google::setup::Answer;

    fn answered(run: &mut Run, card: Asked, value: &str) {
        let answer = Answer {
            values: vec![value.to_owned()],
            at: 1,
            typed: false,
        };
        run.answers.insert(card, answer);
    }

    fn set(run: &mut Run, step: Step, status: Status) {
        run.steps.entry(step).or_default().status = status;
    }

    #[test]
    fn each_change_writes_its_card_and_the_waiting_one_is_the_owners_turn() {
        let new = Run {
            id: "a".to_owned(),
            ..Run::default()
        };
        assert_eq!(due(None, &new), [Card::Path]);
        assert_eq!(waiting(&new), Some(Card::Path));
        let mut path = new.clone();
        path.mode = Mode::GuideBrowser;
        answered(&mut path, Asked::Path, "guide-browser");
        assert_eq!(due(Some(&new), &path), [Card::Services]);
        let mut services = path.clone();
        answered(&mut services, Asked::Services, "gmail");
        assert_eq!(due(Some(&path), &services), [Card::Progress]);
        let mut project = services.clone();
        set(&mut project, Step::Project, Status::Active);
        assert_eq!(due(Some(&services), &project), [Card::Step(Step::Project)]);
        assert_eq!(waiting(&project), Some(Card::Step(Step::Project)));
        let view = step_view(&project, Step::Project, true);
        assert!(view.standing == Standing::Open && view.take_over && !view.watching);
        let mut client = project.clone();
        set(&mut client, Step::Project, Status::Done);
        set(&mut client, Step::Client, Status::Done);
        assert_eq!(due(Some(&project), &client), [Card::Connect]);
        assert_eq!(waiting(&client), Some(Card::Connect));
        let mut done = client.clone();
        done.state = RunState::Done;
        assert_eq!(due(Some(&client), &done), [Card::Connected]);
        assert_eq!(waiting(&done), None);
        assert_eq!(progress(&done, None, true).state, Some("Done"));
        for card in [Card::Path, Card::Step(Step::Apis), Card::Connected] {
            assert_eq!(Card::of_key(&card.key()), Some(card));
        }
    }
}
