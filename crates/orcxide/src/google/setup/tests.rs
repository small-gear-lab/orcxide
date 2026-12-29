use super::blocker::{self, Action, View, Why};
use super::runs::{Change, NONE_RUNNING, OWNER_PICKS_DO_IT_FOR_ME, PERSON_FINISHES, STOPPED};
use super::*;
use crate::google::readiness::{Readiness, State};
use crate::google::store::{Account, Client};
use crate::google::tests::host;

const START: Change = Change::Start {
    mode: None,
    page: None,
    new_app: false,
};

fn answer(card: Asked, values: &[&str]) -> Change {
    Change::Answer {
        card,
        values: values.iter().map(|&v| v.to_owned()).collect(),
    }
}

fn step(step: Step, status: Status) -> Change {
    Change::Step {
        step,
        status,
        note: None,
    }
}

fn account(email: &str, states: &[(Service, State)]) -> Account {
    Account {
        email: email.to_owned(),
        sub: "1".to_owned(),
        client_id: "c.apps.googleusercontent.com".to_owned(),
        project_id: Some("p-1".to_owned()),
        granted: Vec::new(),
        choices: vec![Choice::Gmail],
        ended: None,
        services: states
            .iter()
            .map(|&(service, state)| Readiness {
                service,
                state,
                detail: None,
                enable_url: None,
            })
            .collect(),
        checked_at: None,
        connected_at: 10,
        expires_at: 0,
    }
}

fn client(project: &str) -> Client {
    Client {
        id: "c.apps.googleusercontent.com".to_owned(),
        secret: "s".to_owned(),
        project_id: Some(project.to_owned()),
        saved_at: 5,
    }
}

#[test]
fn a_bot_never_takes_the_clicks_or_finishes_what_is_the_persons() {
    let (host, _) = host("setup-rules", |_, _, _| {
        ("404 Not Found", serde_json::Value::Null)
    });
    let store = &host.store;
    let bot = |change: &Change| {
        store
            .change_setup_run("scout", By::Bot, change, 1)
            .map(|(_, run)| run)
    };
    let owner = |change: &Change| {
        store
            .change_setup_run("scout", By::User, change, 2)
            .map(|(_, run)| run)
    };
    assert_eq!(
        bot(&Change::Done).map_err(|r| r.message),
        Err(NONE_RUNNING.to_owned())
    );
    let refused = bot(&Change::Start {
        mode: Some(Mode::DoItForMe),
        page: None,
        new_app: false,
    });
    assert_eq!(
        refused.expect_err("refused").message,
        OWNER_PICKS_DO_IT_FOR_ME
    );
    let run = bot(&START).expect("started");
    assert_eq!(run.mode, Mode::GuideHere);
    // A second start resumes it.
    assert_eq!(bot(&START).expect("resumed").id, run.id);

    let refused = bot(&answer(Asked::Path, &["do-it-for-me"])).expect_err("card");
    assert!(refused.owner_card);
    let picked = owner(&answer(Asked::Path, &["do-it-for-me"])).expect("picked");
    assert_eq!(picked.mode, Mode::DoItForMe);
    let done = bot(&step(Step::Project, Status::Done)).expect("its step");
    assert_eq!(done.steps[&Step::Project].by, Some(By::Bot));
    let refused = bot(&step(Step::Connect, Status::Done)).expect_err("sign-in");
    assert_eq!(refused.message, PERSON_FINISHES);

    // A step handed to the person stays theirs, but for the sign-in screen once its box is ticked.
    bot(&Change::NeedUser {
        step: Step::Apis,
        note: "Press Enable".to_owned(),
    })
    .expect("handed");
    assert!(bot(&step(Step::Apis, Status::Active)).is_err());
    bot(&Change::NeedUser {
        step: Step::Branding,
        note: "Tick".to_owned(),
    })
    .expect("handed");
    bot(&step(Step::Branding, Status::Done)).expect("read it ticked");
    let done = owner(&answer(Asked::Step, &["done", "apis"])).expect("theirs");
    assert_eq!(done.steps[&Step::Apis].by, Some(By::User));

    // A typed choice of a path that keeps the person clicking is taken and marked.
    let typed = bot(&answer(Asked::Path, &["guide-browser"])).expect("typed");
    assert!(typed.answers[&Asked::Path].typed);
    assert!(bot(&answer(Asked::Path, &["do-it-for-me"])).is_err());
    assert!(bot(&Change::Cancel).is_err());

    bot(&Change::Fail {
        error: "no room".to_owned(),
    })
    .expect("failed");
    assert!(bot(&answer(Asked::Step, &["resume"])).is_err());
    let resumed = owner(&answer(Asked::Step, &["resume"])).expect("continue");
    assert!(resumed.running() && resumed.last_error.is_none());
    let again = owner(&answer(Asked::Step, &["start-over"])).expect("start over");
    assert_ne!(again.id, resumed.id);
    assert!(again.steps.is_empty() && again.answers.contains_key(&Asked::Path));

    owner(&Change::Cancel).expect("stopped");
    owner(&Change::Cancel).expect("stopping twice is once");
    assert_eq!(bot(&Change::Done).expect_err("stopped").message, STOPPED);
    store.forget_setup_run("scout").expect("forgotten");
    assert_eq!(store.setup_run("scout").expect("read"), None);
}

#[test]
fn the_blocker_says_what_is_left_and_which_button_moves_it() {
    let mut run = Run {
        mode: Mode::DoItForMe,
        services: Some(vec![Choice::Gmail, Choice::Calendar]),
        account: Some("me@example.org".to_owned()),
        project_id: Some("p-1".to_owned()),
        ..Run::default()
    };
    for one in Step::ALL {
        run.steps.insert(
            one,
            StepState {
                status: Status::Done,
                ..StepState::default()
            },
        );
    }
    let mut google = View::default();
    let why = |run: &Run, google: &View| {
        blocker::blocker(run, Some(google), None, 0).map(|found| (found.why, found.actions))
    };
    assert_eq!(
        why(&run, &google),
        Some((Why::NoKey, vec![Action::MakeNewKey, Action::ImportKey]))
    );
    google.client = Some(client("p-2"));
    assert!(matches!(
        why(&run, &google),
        Some((Why::KeyOtherProject { .. }, _))
    ));
    google.client = Some(client("p-1"));
    google.accounts = vec![account(
        "me@example.org",
        &[
            (Service::Gmail, State::Ready),
            (Service::Calendar, State::NeedsPermission),
        ],
    )];
    let found = blocker::blocker(&run, Some(&google), None, 0).expect("stuck");
    assert_eq!(
        found.actions_line(),
        "Allow Calendar · Continue without them"
    );
    assert!(blocker::done_refusal(&run, &google).is_some_and(|r| r.contains("Allow Calendar")));
    google.accounts[0].services[1].state = State::Ready;
    assert_eq!(blocker::done_refusal(&run, &google), None);

    // A step left to the person that a working sign-in shows finished is recorded as such.
    run.steps.get_mut(&Step::Publish).expect("step").status = Status::NeedsUser;
    run.steps.get_mut(&Step::Connect).expect("step").status = Status::Pending;
    assert_eq!(
        blocker::finished_outside(&run, &google),
        [Step::Publish, Step::Connect]
    );

    // A step of the bot's with no turn running offers Continue after a while.
    let mut paused = Run {
        mode: Mode::DoItForMe,
        ..Run::default()
    };
    paused.updated_at = 0;
    let at = |turn, now| blocker::blocker(&paused, None, turn, now).map(|found| found.why);
    assert_eq!(at(Some(false), 29_999), None);
    assert_eq!(at(Some(true), 60_000), None);
    assert_eq!(at(Some(false), 30_000), Some(Why::Paused(Step::Account)));
}
