use std::collections::BTreeSet;
use std::path::PathBuf;

use super::{SeenThread, THREAD_DONE_AFTER, Threads};

/// An agent that finished its turn, last heard of at `at`.
fn seen(pane: &str, session: Option<&str>, at: u64) -> SeenThread {
    SeenThread {
        workspace: PathBuf::from("/w"),
        agent: "claude".to_owned(),
        title: "Fix it".to_owned(),
        session: session.map(str::to_owned),
        pane: pane.to_owned(),
        at: Some(at),
        ..SeenThread::default()
    }
}

fn working(pane: &str, session: Option<&str>, at: u64) -> SeenThread {
    SeenThread {
        turn: Some(at),
        protected: true,
        ..seen(pane, session, at)
    }
}

fn none() -> BTreeSet<String> {
    BTreeSet::new()
}

#[test]
fn a_thread_outlives_its_terminal_and_is_done_after_a_week_left_alone() {
    let mut threads = Threads::default();
    let row = threads
        .observe(&seen("p", Some("s"), 1000), 1000)
        .expect("kept");
    assert!(!row.done());
    let before = threads.closed(&none(), 999 + THREAD_DONE_AFTER);
    assert_eq!((before.len(), before[0].done()), (1, false));
    let after = threads.closed(&none(), 1000 + THREAD_DONE_AFTER);
    assert!(after[0].done());
    assert!(threads.get(&row.key).expect("kept").done());
    // One that is open is not among the closed.
    let open = BTreeSet::from([row.key]);
    assert_eq!(threads.closed(&open, 2000), []);
}

#[test]
fn a_running_agent_is_not_done_by_itself_and_one_that_was_cut_off_is_not_kept_as_done() {
    let mut threads = Threads::default();
    let late = 2 * THREAD_DONE_AFTER;
    let row = threads
        .observe(&working("p", Some("s"), 1000), late)
        .expect("kept");
    assert!(!row.done());
    // Its terminal may only be out of reach: shown as done, and as it was when it returns.
    assert!(threads.closed(&none(), late)[0].done());
    assert!(!threads.get(&row.key).expect("kept").done());
}

#[test]
fn done_is_undone_by_a_new_turn_and_not_by_what_repeats_the_old_one() {
    let mut threads = Threads::default();
    let key = threads
        .observe(&seen("p", Some("s"), 1000), 1000)
        .expect("kept")
        .key;
    threads.set_done(&key, true, 2000);
    let row = threads
        .observe(&seen("p", Some("s"), 1000), 3000)
        .expect("kept");
    assert!(row.done());
    let row = threads
        .observe(&working("p", Some("s"), 4000), 4000)
        .expect("kept");
    assert!(!row.done());
    assert_eq!(row.reopened_at, 4000);
}

#[test]
fn reopening_an_old_thread_keeps_it_open_for_another_week() {
    let mut threads = Threads::default();
    let late = 2 * THREAD_DONE_AFTER;
    let key = threads
        .observe(&seen("p", Some("s"), 1000), late)
        .expect("kept")
        .key;
    assert!(threads.get(&key).expect("kept").done());
    threads.set_done(&key, false, late + 1);
    assert!(!threads.closed(&none(), late + THREAD_DONE_AFTER)[0].done());
    assert!(threads.closed(&none(), late + 1 + THREAD_DONE_AFTER)[0].done());
}

#[test]
fn what_is_known_of_a_terminal_moves_to_the_conversation_once_it_is_named() {
    let mut threads = Threads::default();
    let first = threads
        .observe(&seen("p", None, 1000), 1000)
        .expect("kept")
        .key;
    threads.set_done(&first, true, 2000);
    let row = threads
        .observe(&seen("p", Some("s"), 1000), 3000)
        .expect("kept");
    assert!(row.done());
    assert!(threads.get(&first).is_none());
    assert_eq!(threads.closed(&none(), 3000).len(), 1);
}

#[test]
fn a_name_is_not_replaced_by_the_label_of_a_thread_without_one() {
    let mut threads = Threads::default();
    threads.observe(&seen("p", Some("s"), 1000), 1000);
    let nameless = SeenThread {
        title: "New thread".to_owned(),
        untitled: true,
        ..seen("p", Some("s"), 2000)
    };
    assert_eq!(
        threads.observe(&nameless, 2000).expect("kept").title,
        "Fix it"
    );
}

#[test]
fn a_deleted_thread_stays_away_until_it_is_taken_up_again() {
    let mut threads = Threads::default();
    let key = threads
        .observe(&seen("p", Some("s"), 1000), 1000)
        .expect("kept")
        .key;
    threads.delete(&key, true);
    assert!(threads.get(&key).is_none());
    assert_eq!(threads.observe(&seen("p", Some("s"), 1000), 2000), None);
    assert_eq!(threads.closed(&none(), 2000), []);
    // Continued in another terminal.
    assert!(threads.observe(&seen("q", Some("s"), 1000), 3000).is_some());
    threads.delete(&key, true);
    assert!(
        threads
            .observe(&working("q", Some("s"), 4000), 4000)
            .is_some()
    );
    // One without a terminal is gone for good.
    threads.delete(&key, false);
    assert_eq!(threads.closed(&none(), 5000), []);
}

#[test]
fn the_threads_are_read_as_they_were_written_and_by_their_owner_alone() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = std::env::temp_dir().join(format!("orcxide-threads-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let file = root.join("threads.json");
    let mut threads = Threads::load(&file).expect("none yet");
    threads.observe(&seen("p", Some("s"), 1000), 1000);
    threads.save(&file).expect("written");
    let mode = std::fs::metadata(&file).expect("file").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let mut read = Threads::load(&file).expect("read");
    assert_eq!(read.closed(&none(), 2000), threads.closed(&none(), 2000));
    std::fs::write(&file, "not it").expect("written");
    assert!(Threads::load(&file).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_snooze_ends_with_its_time_or_with_a_message() {
    let mut threads = Threads::default();
    let mut seen = SeenThread {
        workspace: "/w".into(),
        agent: "claude".to_owned(),
        pane: "/status/1".to_owned(),
        session: Some("s".to_owned()),
        turn: Some(10),
        ..SeenThread::default()
    };
    let key = seen.key();
    threads.observe(&seen, 20).expect("kept");
    threads.snooze(&key, Some(100), 30);
    assert_eq!(threads.snoozed_in("/status/1", 50), Some(key.as_str()));
    assert_eq!(threads.observe(&seen, 40).expect("kept").snoozed_until, 100);
    assert_eq!(threads.wake_due(99).len(), 0);
    assert_eq!(threads.wake_due(100).len(), 1);
    assert!(
        threads
            .get(&key)
            .is_some_and(|row| row.woke && row.snoozed_until == 0)
    );
    threads.looked_at(&key);
    assert!(!threads.get(&key).expect("kept").woke);
    threads.snooze(&key, Some(500), 200);
    seen.turn = Some(300);
    assert_eq!(threads.observe(&seen, 300).expect("kept").snoozed_until, 0);
}
