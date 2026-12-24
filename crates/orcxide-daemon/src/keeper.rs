//! What is remembered of the sessions, so that they can be brought back after the daemon or the machine restarted.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use orcxide_protocol::{Lost, SessionId};
use orcxide_terminal::SCROLLBACK_BYTES;
use serde::{Deserialize, Serialize};

use crate::store::Store;

/// How often what there is to remember is looked at.
pub const TICK: Duration = Duration::from_secs(1);
/// The screens are written out once in this many ticks: every five seconds, as Orca takes its checkpoints.
pub const SCREENS_EVERY: u32 = 5;
/// A session that went is remembered this much longer. When the machine stops, the programs may end before the daemon
/// does, and they are not to be taken for programs that the user ended.
const GRACE: Duration = Duration::from_secs(5);
/// How many sessions that nothing brought back are carried along.
const LOST: usize = 256;
/// The largest layout that is kept on disk.
const MAX_LAYOUT: usize = 1024 * 1024;

/// The ending of the file of what a session showed.
const SCREEN: &str = ".screen";

fn screen_name(session: SessionId) -> String {
    format!("{session}{SCREEN}")
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Kept {
    /// No number is used again, so that a layout never names another terminal than it meant.
    #[serde(default)]
    pub last_session: SessionId,
    #[serde(default)]
    pub layout: Option<String>,
    #[serde(default)]
    pub sessions: BTreeMap<SessionId, Lost>,
}

struct Remembered {
    session: Lost,
    gone: Option<Instant>,
    /// Since when the agent of the conversation is not seen.
    agent_gone: Option<Instant>,
}

pub struct Keeper {
    /// Absent when nothing can be written.
    store: Option<Store>,
    /// Those of an earlier daemon that are not running.
    lost: BTreeMap<SessionId, Lost>,
    /// Lost ones that run again. They are forgotten once a layout no longer needs them.
    brought_back: BTreeSet<SessionId>,
    running: BTreeMap<SessionId, Remembered>,
    written: Vec<u8>,
    /// The sessions that were remembered when screens were last removed.
    screens_of: BTreeSet<SessionId>,
    finished: bool,
}

impl Keeper {
    /// What `directory` holds, and the keeper of what comes.
    pub fn open(directory: PathBuf) -> (Self, Kept) {
        let (store, mut kept) = match Store::open::<Kept>(directory) {
            Ok((store, kept)) => (Some(store), kept),
            Err(error) => {
                eprintln!("orcxide daemon: sessions are not kept: {error}");
                (None, Kept::default())
            }
        };
        let mut lost = std::mem::take(&mut kept.sessions);
        while lost.len() > LOST {
            lost.pop_first();
        }
        kept.last_session = kept
            .last_session
            .max(lost.keys().next_back().copied().unwrap_or_default());
        let keeper = Self {
            store,
            lost,
            brought_back: BTreeSet::new(),
            running: BTreeMap::new(),
            written: Vec::new(),
            screens_of: BTreeSet::new(),
            finished: false,
        };
        (keeper, kept)
    }

    /// What is known of a session that an earlier daemon ran.
    pub fn lost(&self, session: SessionId) -> Option<&Lost> {
        self.lost.get(&session)
    }

    /// The lost `session` runs again as `now`, showing `screen`.
    pub fn brought_back(&mut self, session: SessionId, now: SessionId, screen: &[u8]) {
        if self.lost.contains_key(&session) {
            self.brought_back.insert(session);
            // So that another restart before the next look does not lose it.
            if !screen.is_empty() {
                self.keep_screen(now, screen);
            }
        }
    }

    /// What the lost `session` showed.
    pub fn screen(&self, session: SessionId) -> Vec<u8> {
        let kept = self.lost.contains_key(&session).then_some(&self.store);
        kept.and_then(Option::as_ref)
            .and_then(|store| {
                store
                    .read(&screen_name(session), SCROLLBACK_BYTES as u64)
                    .ok()
            })
            .unwrap_or_default()
    }

    /// Write out what `session` shows now.
    pub fn keep_screen(&self, session: SessionId, screen: &[u8]) {
        if let Some(store) = &self.store
            && !self.finished
            && let Err(error) = store.write(&screen_name(session), screen)
        {
            eprintln!("orcxide daemon: the screen of a session could not be kept: {error}");
        }
    }

    /// A window said what it looks like now, with the new numbers of what it brought back.
    pub fn laid_out(&mut self) {
        for session in std::mem::take(&mut self.brought_back) {
            self.lost.remove(&session);
        }
    }

    /// Take what runs now, and write what changed.
    pub fn keep(
        &mut self,
        last_session: SessionId,
        layout: Option<String>,
        running: Vec<(SessionId, Lost)>,
        now: Instant,
    ) {
        if self.finished {
            return;
        }
        for remembered in self.running.values_mut() {
            remembered.gone.get_or_insert(now);
        }
        for (id, mut session) in running {
            let mut agent_gone = None;
            // An agent is forgotten as late as a session.
            if session.conversation.is_none()
                && let Some(before) = self.running.get(&id)
                && before.session.conversation.is_some()
            {
                let since = before.agent_gone.unwrap_or(now);
                if now - since < GRACE {
                    session
                        .conversation
                        .clone_from(&before.session.conversation);
                    agent_gone = Some(since);
                }
            }
            let gone = None;
            let remembered = Remembered {
                session,
                gone,
                agent_gone,
            };
            self.running.insert(id, remembered);
        }
        self.running
            .retain(|_, r| r.gone.is_none_or(|gone| now - gone < GRACE));
        let mut sessions = self.lost.clone();
        sessions.extend(self.running.iter().map(|(id, r)| (*id, r.session.clone())));
        self.remove_screens(&sessions);
        let kept = Kept {
            last_session,
            layout: layout.filter(|layout| layout.len() <= MAX_LAYOUT),
            sessions,
        };
        self.write(&kept);
    }

    /// Remove the screens of the sessions that are not remembered any more.
    fn remove_screens(&mut self, remembered: &BTreeMap<SessionId, Lost>) {
        let Some(store) = &self.store else {
            return;
        };
        let now: BTreeSet<SessionId> = remembered.keys().copied().collect();
        if now == self.screens_of {
            return;
        }
        for name in store.names() {
            let session = name.strip_suffix(SCREEN).and_then(|id| id.parse().ok());
            if session.is_some_and(|id| !now.contains(&id)) {
                store.remove(&name);
            }
        }
        self.screens_of = now;
    }

    fn write(&mut self, kept: &Kept) {
        let Some(store) = &self.store else {
            return;
        };
        let written = Store::state(kept).and_then(|bytes| {
            if bytes != self.written {
                store.write_state(&bytes)?;
                self.written = bytes;
            }
            Ok(())
        });
        if let Err(error) = written {
            eprintln!("orcxide daemon: the sessions could not be kept: {error}");
        }
    }

    /// The daemon stops: what happens from here on is its own doing, and is not remembered.
    pub const fn finish(&mut self) {
        self.finished = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(directory: &str) -> Lost {
        Lost {
            directory: Some(directory.into()),
            conversation: None,
        }
    }

    #[test]
    fn an_agent_is_forgotten_a_while_after_it_left() {
        let root = std::env::temp_dir().join(format!("orcxide-agent-{}", std::process::id()));
        let now = Instant::now();
        let (mut keeper, _) = Keeper::open(root.join("sessions"));
        let mut talking = session("/a");
        talking.conversation = Some(orcxide_protocol::Conversation {
            agent: "claude".to_owned(),
            id: "c-1".to_owned(),
            transcript: None,
        });
        let kept = |root: &std::path::Path| {
            let (keeper, _) = Keeper::open(root.join("sessions"));
            keeper.lost(1).and_then(|lost| lost.conversation.clone())
        };
        keeper.keep(1, None, vec![(1, talking.clone())], now);
        keeper.keep(1, None, vec![(1, session("/a"))], now + GRACE / 4);
        assert_eq!(kept(&root), talking.conversation);
        keeper.keep(1, None, vec![(1, session("/a"))], now + GRACE * 2);
        assert_eq!(kept(&root), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_session_is_forgotten_a_while_after_it_went_and_numbers_go_on() {
        let root = std::env::temp_dir().join(format!("orcxide-keeper-{}", std::process::id()));
        let now = Instant::now();
        let (mut keeper, _) = Keeper::open(root.join("sessions"));
        let layout = Some("layout".to_owned());
        keeper.keep(
            2,
            layout.clone(),
            vec![(1, session("/a")), (2, session("/b"))],
            now,
        );
        keeper.keep(2, layout.clone(), vec![(2, session("/b"))], now + GRACE / 2);
        assert_eq!(Keeper::open(root.join("sessions")).1.layout, layout);
        let (reopened, kept) = Keeper::open(root.join("sessions"));
        assert!(reopened.lost(1).is_some() && reopened.lost(2).is_some());
        assert_eq!(kept.last_session, 2);
        keeper.keep(2, layout.clone(), vec![(2, session("/b"))], now + GRACE * 2);
        let (mut reopened, _) = Keeper::open(root.join("sessions"));
        assert_eq!(
            (reopened.lost(1), reopened.lost(2)),
            (None, Some(&session("/b")))
        );
        // One that runs again is carried until a layout was told.
        reopened.brought_back(2, 3, b"shown");
        assert!(reopened.lost(2).is_some() && root.join("sessions/3.screen").exists());
        reopened.laid_out();
        assert_eq!(reopened.lost(2), None);
        // What is not remembered has no screen on disk.
        reopened.keep(3, layout, vec![(4, session("/c"))], now);
        assert!(!root.join("sessions/3.screen").exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
