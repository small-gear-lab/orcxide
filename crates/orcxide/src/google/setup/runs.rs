// Who may move which part of a setup, and what each card's answer changes. Ported from Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/main/google/google-setup-rules.ts
//   src/main/google/google-setup-runs.ts
//   src/main/google/google-setup-revive.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The runs as they are kept beside the other files of Google, and the changes to them. Nothing a bot sends hands it
//! the clicks back: only an owner's answer leaves "Guide me here".

use std::collections::BTreeMap;

use super::{Answer, Asked, By, KeyMissed, Kind, Mode, Run, RunState, Status, Step, StepState};
use crate::google::scopes::Choice;
use crate::google::store::Store;

const FILE: &str = "setup-runs.json";

pub type Runs = BTreeMap<String, Run>;

pub const PERSON_FINISHES: &str = "Only the person can finish this step (signing in, or a step they took): it \
    finishes when they press Done on its card. Tell them what is left, if anything.";
pub const BOT_CANNOT_TAKE_CLICKS: &str = "Only your owner can hand the clicking back to you. Ask them to press Take \
    over from here on the card.";
const BOT_CANNOT_PICK_DO_IT_FOR_ME: &str = "Only your owner can pick Do it for me. Ask them to pick it on the Google \
    setup card in the Home Chat where the setup's cards are.";
pub const OWNER_RECOVERS: &str = "Only your owner presses Make a new key, Continue or Start over, on the setup card. \
    Tell them which one, in those words.";
pub const OWNER_PICKS_DO_IT_FOR_ME: &str =
    "Your owner picks Do it for me on the setup card; start without --mode and ask them.";
pub const FINISHED_OUTSIDE: &str = "Finished outside the card: Google is connected and ready.";
pub const STOPPED: &str = "Your owner stopped this Google setup. Start it again only if they ask.";
pub const NONE_RUNNING: &str = "No Google setup is running for this bot. Start one with `orcxide bot google-setup \
    start`.";

/// A change that is not made. `owner_card` when only the owner's press on a card makes it, so that the card is
/// brought back to them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub message: String,
    pub owner_card: bool,
}

impl From<String> for Refused {
    fn from(message: String) -> Self {
        Self {
            message,
            owner_card: false,
        }
    }
}

fn refuse(message: &str) -> Refused {
    message.to_owned().into()
}

fn owners(message: &str) -> Refused {
    Refused {
        message: message.to_owned(),
        owner_card: true,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Start {
        mode: Option<Mode>,
        page: Option<String>,
        new_app: bool,
    },
    Step {
        step: Step,
        status: Status,
        note: Option<String>,
    },
    NeedUser {
        step: Step,
        note: String,
    },
    Set {
        account: Option<String>,
        accounts: Option<Vec<String>>,
        kind: Option<Kind>,
        project_id: Option<String>,
        services: Option<Vec<Choice>>,
        page: Option<String>,
    },
    Answer {
        card: Asked,
        values: Vec<String>,
    },
    Done,
    /// The key was seen not to arrive; never sent by a bot.
    KeyMissed {
        reason: Option<String>,
    },
    /// A working sign-in shows these steps finished; never sent by a bot.
    FinishedOutside {
        steps: Vec<Step>,
    },
    Fail {
        error: String,
    },
    Cancel,
}

fn id() -> String {
    // Without the system's random bytes the time still tells two runs of one bot apart.
    crate::bot_tool_oauth::random()
        .unwrap_or_else(|_| jiff::Timestamp::now().as_nanosecond().to_string())
}

fn start_mode(actor: By, asked: Option<Mode>) -> Result<Mode, Refused> {
    match (actor, asked) {
        (By::User, asked) => Ok(asked.unwrap_or(Mode::Unchosen)),
        (By::Bot, Some(Mode::DoItForMe)) => Err(refuse(OWNER_PICKS_DO_IT_FOR_ME)),
        (By::Bot, asked) => Ok(asked.unwrap_or(Mode::GuideHere)),
    }
}

/// Finished only by the owner's Done: signing in, a step handed to the person, and "Let me do this one".
fn person_owned(run: &Run, step: Step) -> bool {
    step == Step::Connect || run.person_step == Some(step) || run.status(step) == Status::NeedsUser
}

const IMPORTED_STEPS: [Step; 7] = [
    Step::Account,
    Step::Project,
    Step::Apis,
    Step::Branding,
    Step::Links,
    Step::Publish,
    Step::Client,
];

fn step_of(value: Option<&String>) -> Option<Step> {
    value.and_then(|value| Step::named(value))
}

fn set_step(run: &mut Run, step: Step, status: Status, by: Option<By>, now: i64) {
    let state = StepState {
        status,
        by,
        at: now,
        note: None,
    };
    run.steps.insert(step, state);
}

/// The answers of a step's card and of the buttons of a blocker.
fn step_answer(run: &mut Run, actor: By, values: &[String], now: i64) -> Result<(), Refused> {
    let first = values.first().map_or_default(String::as_str);
    let bot = actor == By::Bot;
    if matches!(first, "redo" | "resume" | "start-over") && bot {
        return Err(owners(OWNER_RECOVERS));
    }
    match (first, step_of(values.get(1))) {
        // Continue only wakes the bot; a stopped run and Start over are `revived`.
        ("resume" | "start-over", _) => {}
        ("redo", Some(step)) => {
            set_step(run, step, Status::Active, None, now);
            if step == Step::Client {
                run.steps.remove(&Step::Connect);
                run.key_missed = None;
            }
        }
        ("take-over", _) => {
            if bot {
                return Err(owners(BOT_CANNOT_TAKE_CLICKS));
            }
            run.mode = Mode::DoItForMe;
            run.person_step = None;
            // Steps handed to the person go back to the bot.
            let handed: Vec<Step> = Step::ALL
                .into_iter()
                .filter(|&s| run.status(s) == Status::NeedsUser)
                .collect();
            for step in handed {
                set_step(run, step, Status::Active, None, now);
            }
        }
        ("let-me", Some(step)) => run.person_step = Some(step),
        ("done", Some(step)) => {
            if bot {
                return Err(owners(PERSON_FINISHES));
            }
            let theirs = person_owned(run, step) || run.person_does(step);
            let by = if theirs { By::User } else { By::Bot };
            set_step(run, step, Status::Done, Some(by), now);
            if step == Step::Client {
                run.key_missed = None;
            }
            if run.person_step == Some(step) {
                run.person_step = None;
            }
        }
        _ => {
            return Err(refuse(
                "A step answer is take-over, let-me <step>, done <step>, redo <step>, resume or \
                         start-over.",
            ));
        }
    }
    Ok(())
}

/// What a card's answer changes: the path, "Take over from here", "Let me do this one". The bot records typed answers
/// too, but none that would give it clicks the person kept.
fn record_answer(
    run: &mut Run,
    actor: By,
    card: Asked,
    values: &[String],
    now: i64,
) -> Result<(), Refused> {
    let first = values.first().map_or_default(String::as_str);
    let bot = actor == By::Bot;
    match card {
        Asked::Path if first == "import" || first == "not-now" => {
            if bot {
                return Err(owners(
                    "Only your owner imports a setup file or stops the setup.",
                ));
            }
            if first == "not-now" {
                run.state = RunState::Cancelled;
            } else {
                // The team's app is in: only the owner's sign-in is left.
                for step in IMPORTED_STEPS {
                    set_step(run, step, Status::Skipped, None, now);
                }
            }
        }
        Asked::Path => {
            let mode = Mode::chosen(first)
                .ok_or_else(|| refuse("Choose do-it-for-me, guide-here or guide-browser."))?;
            if bot && mode == Mode::DoItForMe && run.mode != Mode::DoItForMe {
                return Err(owners(if run.answers.contains_key(&Asked::Path) {
                    BOT_CANNOT_TAKE_CLICKS
                } else {
                    BOT_CANNOT_PICK_DO_IT_FOR_ME
                }));
            }
            run.mode = mode;
            run.person_step = None;
        }
        Asked::Step => step_answer(run, actor, values, now)?,
        Asked::Account => {
            if first == "other" {
                // The bot has the person sign in to another one, then records it.
                run.account = None;
                set_step(run, Step::Account, Status::Active, None, now);
            } else {
                run.account = Some(first.to_owned());
            }
        }
        Asked::Kind => {
            run.kind = Some(match first {
                "work" => Kind::Work,
                "personal" => Kind::Personal,
                _ => return Err(refuse("Choose work or personal.")),
            });
        }
        Asked::Services => {
            run.services = Some(
                Choice::ALL
                    .into_iter()
                    .filter(|choice| values.iter().any(|value| value == choice.name()))
                    .collect(),
            );
        }
    }
    let answer = Answer {
        values: values.to_vec(),
        at: now,
        typed: bot,
    };
    run.answers.insert(card, answer);
    Ok(())
}

/// What the bot found out: the account, the project, the services and its tab.
fn set_found(run: &mut Run, change: &Change) {
    let Change::Set {
        account,
        accounts,
        kind,
        project_id,
        services,
        page,
    } = change
    else {
        return;
    };
    if let Some(account) = account {
        run.account = Some(account.clone());
    }
    if let Some(accounts) = accounts {
        run.accounts.clone_from(accounts);
    }
    if let Some(kind) = kind {
        run.kind = Some(*kind);
    }
    if let Some(project_id) = project_id {
        run.project_id = Some(project_id.clone());
    }
    if let Some(services) = services {
        run.services = Some(services.clone());
    }
    if let Some(page) = page {
        run.browser_page_id = Some(page.clone());
    }
}

fn change_run(run: &mut Run, actor: By, change: &Change, now: i64) -> Result<(), Refused> {
    match change {
        Change::Start { .. } => {}
        Change::Step { step, status, note } => {
            let step = *step;
            // A step handed to the person stays theirs: no change of it by the bot, so that it cannot reopen it to
            // finish it. Branding's policy box is the person's tick; once the bot reads it ticked it may finish.
            if actor == By::Bot
                && !(step == Step::Branding && *status == Status::Done)
                && (run.status(step) == Status::NeedsUser
                    || status.finished() && person_owned(run, step))
            {
                return Err(owners(PERSON_FINISHES));
            }
            let by = (*status == Status::Done).then(|| {
                if run.person_does(step) {
                    By::User
                } else {
                    By::Bot
                }
            });
            run.steps.insert(
                step,
                StepState {
                    status: *status,
                    by,
                    at: now,
                    note: note.clone(),
                },
            );
            if step == Step::Client {
                run.key_missed = None;
            }
            if *status == Status::Done && run.person_step == Some(step) {
                run.person_step = None;
            }
        }
        Change::NeedUser { step, note } => {
            run.steps.insert(
                *step,
                StepState {
                    status: Status::NeedsUser,
                    by: None,
                    at: now,
                    note: Some(note.clone()),
                },
            );
        }
        Change::Set { .. } => set_found(run, change),
        Change::Answer { card, values } => record_answer(run, actor, *card, values, now)?,
        Change::KeyMissed { reason } => {
            run.key_missed = Some(KeyMissed {
                at: now,
                reason: reason.clone(),
            });
        }
        Change::FinishedOutside { steps } => {
            if actor == By::Bot {
                return Err(owners(PERSON_FINISHES));
            }
            for &step in steps {
                if !run.status(step).finished() {
                    set_step(run, step, Status::Done, None, now);
                    if let Some(state) = run.steps.get_mut(&step) {
                        state.note = Some(FINISHED_OUTSIDE.to_owned());
                    }
                    if run.person_step == Some(step) {
                        run.person_step = None;
                    }
                }
            }
        }
        Change::Done => {
            run.state = RunState::Done;
            run.person_step = None;
        }
        Change::Fail { error } => {
            run.state = RunState::Failed;
            run.last_error = Some(error.clone());
        }
        Change::Cancel => {
            if actor == By::Bot {
                return Err(refuse("Only your owner can stop the setup."));
            }
            run.state = RunState::Cancelled;
        }
    }
    Ok(())
}

/// The owner's Start over, a new run that keeps their choices, and Continue on a stopped one.
fn revived(current: &Run, actor: By, change: &Change, now: i64) -> Option<Run> {
    let Change::Answer {
        card: Asked::Step,
        values,
    } = change
    else {
        return None;
    };
    if actor != By::User {
        return None;
    }
    let answer = Answer {
        values: values.clone(),
        at: now,
        typed: false,
    };
    let mut answers = current.answers.clone();
    match values.first().map(String::as_str)? {
        "start-over" => {
            // An imported app's path is not kept: its skipped steps start again too.
            answers.retain(|card, answer| match card {
                Asked::Path => answer.values.first().is_none_or(|v| v != "import"),
                Asked::Services | Asked::Account | Asked::Kind => true,
                Asked::Step => false,
            });
            answers.insert(Asked::Step, answer);
            Some(Run {
                id: id(),
                bot: current.bot.clone(),
                state: RunState::Running,
                mode: current.mode,
                answers,
                account: current.account.clone(),
                accounts: current.accounts.clone(),
                kind: current.kind,
                services: current.services.clone(),
                browser_page_id: current.browser_page_id.clone(),
                new_app: current.new_app,
                started_at: now,
                updated_at: now,
                revision: current.revision + 1,
                ..Run::default()
            })
        }
        "resume" if current.state == RunState::Failed => {
            answers.insert(Asked::Step, answer);
            Some(Run {
                state: RunState::Running,
                last_error: None,
                answers,
                updated_at: now,
                revision: current.revision + 1,
                ..current.clone()
            })
        }
        _ => None,
    }
}

/// A Done after orcxide already finished the run from a working sign-in changes nothing.
fn late_done(change: &Change) -> bool {
    match change {
        Change::Done => true,
        Change::Answer {
            card: Asked::Step,
            values,
        } => values.first().is_some_and(|v| v == "done"),
        _ => false,
    }
}

/// The run of `bot` after `change`, without keeping it.
fn applied(
    current: Option<&Run>,
    bot: &str,
    actor: By,
    change: &Change,
    now: i64,
) -> Result<Run, Refused> {
    if let Change::Start {
        mode,
        page,
        new_app,
    } = change
    {
        let imported = current.is_some_and(|run| {
            let path = run.answers.get(&Asked::Path);
            path.and_then(|a| a.values.first())
                .is_some_and(|v| v == "import")
        });
        // A bot resumes a running setup rather than restarting it, which could lift Guide me here. A new-app start
        // only marks it; one that imported the team's file makes none, so a new app starts over.
        if let Some(run) = current
            && run.running()
            && (actor == By::Bot || *new_app)
            && !(*new_app && imported)
        {
            let mut run = run.clone();
            if *new_app && !run.new_app {
                run.new_app = true;
                run.updated_at = now;
                run.revision += 1;
            }
            return Ok(run);
        }
        return Ok(Run {
            id: id(),
            bot: bot.to_owned(),
            mode: start_mode(actor, *mode)?,
            browser_page_id: page.clone(),
            new_app: *new_app,
            started_at: now,
            updated_at: now,
            revision: current.map_or(0, |run| run.revision) + 1,
            ..Run::default()
        });
    }
    if let Some(revived) = current.and_then(|run| revived(run, actor, change, now)) {
        return Ok(revived);
    }
    match current {
        // A second Stop is already done.
        Some(run) if *change == Change::Cancel && actor == By::User && !run.running() => {
            Ok(run.clone())
        }
        Some(run) if run.state == RunState::Cancelled => Err(refuse(STOPPED)),
        Some(run) if run.state == RunState::Done && late_done(change) => Ok(run.clone()),
        Some(run) if run.running() => {
            let mut next = run.clone();
            change_run(&mut next, actor, change, now)?;
            next.updated_at = now;
            next.revision += 1;
            Ok(next)
        }
        _ => Err(refuse(NONE_RUNNING)),
    }
}

impl Store {
    pub fn setup_runs(&self) -> Result<Runs, String> {
        self.read(FILE)
    }

    pub fn setup_run(&self, bot: &str) -> Result<Option<Run>, String> {
        Ok(self.setup_runs()?.remove(bot))
    }

    /// Change the run of `bot`: what it was, and what it is now.
    pub fn change_setup_run(
        &self,
        bot: &str,
        actor: By,
        change: &Change,
        now: i64,
    ) -> Result<(Option<Run>, Run), Refused> {
        self.locked(|| {
            let mut runs = self.setup_runs()?;
            let before = runs.get(bot).cloned();
            let after = match applied(before.as_ref(), bot, actor, change, now) {
                Ok(after) => after,
                Err(refused) => return Ok(Err(refused)),
            };
            runs.insert(bot.to_owned(), after.clone());
            self.write(FILE, &runs)?;
            Ok(Ok((before, after)))
        })?
    }

    /// Change what is known of the cards of the run `id`, which no rule guards.
    pub fn mark_setup_run(
        &self,
        bot: &str,
        id: &str,
        mark: impl FnOnce(&mut Run),
    ) -> Result<Option<Run>, String> {
        self.locked(|| {
            let mut runs = self.setup_runs()?;
            let Some(run) = runs.get_mut(bot).filter(|run| run.id == id) else {
                return Ok(None);
            };
            mark(run);
            let run = run.clone();
            self.write(FILE, &runs)?;
            Ok(Some(run))
        })
    }

    /// Drop the run of a bot that is removed.
    pub fn forget_setup_run(&self, bot: &str) -> Result<(), String> {
        self.locked(|| {
            let mut runs = self.setup_runs()?;
            if runs.remove(bot).is_none() {
                return Ok(());
            }
            self.write(FILE, &runs)
        })
    }
}
