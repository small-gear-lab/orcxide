//! What is remembered of the sessions, so that they can be brought back after the daemon or the machine restarted.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use orcxide_protocol::SessionId;
use serde::{Deserialize, Serialize};

use crate::store::Store;

/// How often what there is to remember is looked at.
pub const TICK: Duration = Duration::from_secs(1);
/// A session that went is remembered this much longer. When the machine stops, the programs may end before the daemon
/// does, and they are not to be taken for programs that the user ended.
const GRACE: Duration = Duration::from_secs(5);
/// How many sessions that nothing brought back are carried along.
const LOST: usize = 256;
/// The largest layout that is kept on disk.
const MAX_LAYOUT: usize = 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptSession {
    /// Where the program was.
    #[serde(default)]
    pub directory: Option<PathBuf>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Kept {
    /// No number is used again, so that a layout never names another terminal than it meant.
    #[serde(default)]
    pub last_session: SessionId,
    #[serde(default)]
    pub layout: Option<String>,
    #[serde(default)]
    pub sessions: BTreeMap<SessionId, KeptSession>,
}

struct Remembered {
    session: KeptSession,
    gone: Option<Instant>,
}

pub struct Keeper {
    /// Absent when nothing can be written.
    store: Option<Store>,
    /// Those of an earlier daemon that are not running.
    lost: BTreeMap<SessionId, KeptSession>,
    /// Lost ones that run again. They are forgotten once a layout no longer needs them.
    brought_back: BTreeSet<SessionId>,
    running: BTreeMap<SessionId, Remembered>,
    written: Vec<u8>,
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
            finished: false,
        };
        (keeper, kept)
    }

    /// What is known of a session that an earlier daemon ran.
    pub fn lost(&self, session: SessionId) -> Option<&KeptSession> {
        self.lost.get(&session)
    }

    pub fn brought_back(&mut self, session: SessionId) {
        if self.lost.contains_key(&session) {
            self.brought_back.insert(session);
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
        running: Vec<(SessionId, KeptSession)>,
        now: Instant,
    ) {
        if self.finished {
            return;
        }
        for remembered in self.running.values_mut() {
            remembered.gone.get_or_insert(now);
        }
        for (id, session) in running {
            let gone = None;
            self.running.insert(id, Remembered { session, gone });
        }
        self.running
            .retain(|_, r| r.gone.is_none_or(|gone| now - gone < GRACE));
        let mut sessions = self.lost.clone();
        sessions.extend(self.running.iter().map(|(id, r)| (*id, r.session.clone())));
        let kept = Kept {
            last_session,
            layout: layout.filter(|layout| layout.len() <= MAX_LAYOUT),
            sessions,
        };
        self.write(&kept);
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

    fn session(directory: &str) -> KeptSession {
        KeptSession {
            directory: Some(directory.into()),
        }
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
        keeper.keep(2, layout, vec![(2, session("/b"))], now + GRACE * 2);
        let (mut reopened, _) = Keeper::open(root.join("sessions"));
        assert_eq!(
            (reopened.lost(1), reopened.lost(2)),
            (None, Some(&session("/b")))
        );
        // One that runs again is carried until a layout was told.
        reopened.brought_back(2);
        assert!(reopened.lost(2).is_some());
        reopened.laid_out();
        assert_eq!(reopened.lost(2), None);
        let _ = std::fs::remove_dir_all(root);
    }
}
