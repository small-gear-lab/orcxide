//! Memory Saver: a tab that was not looked at for long is unloaded, and loaded again when it is shown or spoken to.
//! The browser keeps the tab, so its number, its history and its place are what they were.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/shared/browser/guest-lifecycle/browser-memory-saver.ts` and
//! `src/main/browser/guest-lifecycle/browser-page-idle-discard.ts`, `browser-page-idle-episode.ts`,
//! `browser-page-urgent-discard.ts`, `browser-page-agent-hold.ts` and `src/main/memory/system-memory-pressure.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

pub mod guard;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{BrowserTab, Session};
use guard::Guard;

pub const DEFAULT_HOURS: u64 = 4;
pub const MIN_HOURS: u64 = 1;
pub const MAX_HOURS: u64 = 168;

/// The file of the profile that names the tabs that are unloaded.
const UNLOADED: &str = "orcxide-unloaded.json";
/// The file of the profile that says when an agent used each tab.
const HELD: &str = "orcxide-held.json";
/// How long a tab that an agent used is left loaded: it spans the pauses between the steps of one.
const AGENT_HOLD: Duration = Duration::from_mins(30);
/// A tab that was come back to more often than this is not worth unloading.
const REVISITS: u32 = 15;
/// How long a tab is out of view before low memory may unload it.
const URGENT_HIDDEN: Duration = Duration::from_mins(10);
/// Available memory, in KiB, at or under which it is critically low.
const CRITICAL_KB: u64 = 400 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub enabled: bool,
    pub idle: Duration,
}

impl Policy {
    /// What the settings say; `hours` is 0 when they say none.
    pub fn of(enabled: Option<bool>, hours: u16) -> Self {
        let hours = hours_of(hours);
        Self {
            enabled: enabled.unwrap_or(true),
            idle: Duration::from_secs(hours * 60 * 60),
        }
    }
}

/// The hours that are in use for what the settings say.
pub fn hours_of(said: u16) -> u64 {
    match said {
        0 => DEFAULT_HOURS,
        hours => u64::from(hours).clamp(MIN_HOURS, MAX_HOURS),
    }
}

/// The directories under `root` in which a browser says where it listens: the profiles, and those of SSH hosts.
pub fn running(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut rest = vec![(root.to_owned(), 0)];
    while let Some((directory, depth)) = rest.pop() {
        if directory.join("DevToolsActivePort").exists() {
            found.push(directory);
        } else if depth == 0 || directory.starts_with(root.join(crate::browser::route::HOSTS)) {
            let inner = fs::read_dir(&directory).into_iter().flatten().flatten();
            let inner = inner.filter(|entry| entry.path().is_dir());
            rest.extend(inner.map(|entry| (entry.path(), depth + 1)));
        }
    }
    found
}

/// Whether the computer is about to run out of memory. A reading that fails never says so.
pub fn memory_critical() -> bool {
    fs::read_to_string("/proc/meminfo").is_ok_and(|said| critical(&said))
}

fn critical(meminfo: &str) -> bool {
    meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .is_some_and(|available| available <= CRITICAL_KB)
}

/// What an unloaded tab is listed as: the browser lists the page that ended it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unloaded {
    pub title: String,
    pub url: String,
}

fn read<T: Default + for<'a> Deserialize<'a>>(profile: &Path, name: &str) -> T {
    fs::read(profile.join(name))
        .ok()
        .and_then(|read| serde_json::from_slice(&read).ok())
        .unwrap_or_default()
}

fn keep<T: Serialize>(profile: &Path, name: &str, kept: &T) -> Result<(), String> {
    let written = serde_json::to_vec(kept).map_err(|error| error.to_string())?;
    fs::write(profile.join(name), written).map_err(|error| error.to_string())
}

pub fn unloaded(profile: &Path) -> BTreeMap<String, Unloaded> {
    read(profile, UNLOADED)
}

/// Forget what was kept of the tabs of a browser that has ended: the next one numbers its own.
pub fn forget(profile: &Path) {
    for name in [UNLOADED, HELD] {
        // There is usually none.
        let _ = fs::remove_file(profile.join(name));
    }
}

/// Load the tab of `session` again when it was unloaded; it is the one that is attached.
pub fn wake(session: &mut Session, id: &str) -> Result<(), String> {
    let mut gone = unloaded(&session.profile);
    if gone.remove(id).is_none() {
        return Ok(());
    }
    session.call("Page.reload", &serde_json::json!({}))?;
    keep(&session.profile, UNLOADED, &gone)?;
    // A page that cannot be loaded now says so itself.
    let _ = session.wait_for_the_page();
    Ok(())
}

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Note that an agent uses the tab `id`.
pub fn hold(profile: &Path, id: &str) {
    let now = seconds();
    let mut held: BTreeMap<String, u64> = read(profile, HELD);
    held.retain(|_, at| now.saturating_sub(*at) < AGENT_HOLD.as_secs());
    held.insert(id.to_owned(), now);
    // Without the note the tab may be unloaded between two steps, and is loaded again by the second.
    let _ = keep(profile, HELD, &held);
}

fn held(profile: &Path) -> BTreeSet<String> {
    let now = seconds();
    let held: BTreeMap<String, u64> = read(profile, HELD);
    held.into_iter()
        .filter(|(_, at)| now.saturating_sub(*at) < AGENT_HOLD.as_secs())
        .map(|(id, _)| id)
        .collect()
}

/// How long one tab has been out of view.
#[derive(Debug, Default)]
struct Episode {
    hidden: Option<Instant>,
    revisits: u32,
    /// The address and title when it went out of view; a title that changes there is work that goes on behind.
    left: Option<(String, String)>,
    busy: bool,
}

/// Which tabs are due to be unloaded.
#[derive(Debug, Default)]
pub struct Schedule {
    tabs: BTreeMap<String, Episode>,
}

impl Schedule {
    /// Take in what the tabs are now; `visible` is the one that a person looks at.
    pub fn observe(&mut self, now: Instant, pages: &[BrowserTab], visible: Option<&str>) {
        self.tabs
            .retain(|id, _| pages.iter().any(|page| page.id == *id));
        for page in pages {
            let episode = self.tabs.entry(page.id.clone()).or_default();
            if visible == Some(&*page.id) {
                if episode.hidden.take().is_some() {
                    episode.revisits += 1;
                }
                episode.left = None;
                episode.busy = false;
                continue;
            }
            episode.hidden.get_or_insert(now);
            match &episode.left {
                Some((url, title)) if *url == page.url => {
                    episode.busy |= *title != page.title;
                }
                _ => {
                    episode.left = Some((page.url.clone(), page.title.clone()));
                    episode.busy = false;
                }
            }
        }
    }

    fn hidden_for(&self, id: &str, now: Instant) -> Option<Duration> {
        let episode = self.tabs.get(id)?;
        if episode.revisits > REVISITS || episode.busy {
            return None;
        }
        Some(now.saturating_duration_since(episode.hidden?))
    }

    /// The tabs to unload now, each with those that draw in the same process as it: they go together or not at all.
    /// With memory critically low, the one that was out of view longest is added.
    pub fn due(
        &self,
        now: Instant,
        pages: &[BrowserTab],
        policy: Policy,
        critical: bool,
    ) -> Vec<Vec<String>> {
        if !policy.enabled {
            return Vec::new();
        }
        let groups = groups(pages);
        // How long all of a group have been out of view.
        let hidden = |group: &Vec<String>| {
            group
                .iter()
                .map(|id| self.hidden_for(id, now))
                .try_fold(Duration::MAX, |least, one| Some(least.min(one?)))
        };
        let mut due: Vec<Vec<String>> = groups
            .iter()
            .filter(|group| hidden(group).is_some_and(|hidden| hidden >= policy.idle))
            .cloned()
            .collect();
        if due.is_empty() && critical {
            let oldest = groups
                .into_iter()
                .filter_map(|group| Some((hidden(&group)?, group)))
                .filter(|(hidden, _)| *hidden >= URGENT_HIDDEN)
                .max_by_key(|(hidden, _)| *hidden);
            due.extend(oldest.map(|(_, group)| group));
        }
        due
    }
}

/// The tabs that a page opened draw in its process: those that are so tied, together.
fn groups(pages: &[BrowserTab]) -> Vec<Vec<String>> {
    let mut groups: Vec<BTreeSet<&str>> = Vec::new();
    for page in pages {
        let mut tied = BTreeSet::from([page.id.as_str()]);
        let opener = page.opener.as_deref();
        tied.extend(opener.filter(|opener| pages.iter().any(|page| page.id == *opener)));
        groups.retain(|group| {
            let apart = group.is_disjoint(&tied);
            if !apart {
                tied.extend(group);
            }
            apart
        });
        groups.push(tied);
    }
    groups
        .into_iter()
        .map(|group| group.into_iter().map(str::to_owned).collect())
        .collect()
}

/// Watches the tabs of the browsers, and unloads those that are due.
#[derive(Default)]
pub struct Keeper {
    guards: BTreeMap<(PathBuf, String), Guard>,
    schedules: BTreeMap<PathBuf, Schedule>,
}

impl Keeper {
    /// Watch the tab `id`, so that what is typed there from now on is known of.
    pub fn watch(&mut self, profile: &Path, id: &str) {
        let key = (profile.to_owned(), id.to_owned());
        // Nothing is asked of an unloaded tab, which answers nothing.
        if unloaded(profile).contains_key(id) || self.guards.get(&key).is_some_and(Guard::alive) {
            return;
        }
        if let Ok(guard) = Guard::watch(profile, id) {
            self.guards.insert(key, guard);
        }
    }

    /// Look at the tabs of the browser of `profile`, and unload those that are due; they are given back.
    pub fn tick(
        &mut self,
        now: Instant,
        profile: &Path,
        visible: Option<&str>,
        policy: Policy,
        critical: bool,
    ) -> Vec<String> {
        // Without a browser there is nothing to unload.
        let listed = Session::connect(profile)
            .and_then(|mut session| Ok((session.pages()?, session.docked_tools()?)));
        let Ok((pages, docked)) = listed else {
            self.schedules.remove(profile);
            self.guards.retain(|(of, _), _| of != profile);
            return Vec::new();
        };
        let gone = unloaded(profile);
        self.guards
            .retain(|(of, id), _| of != profile || pages.iter().any(|page| page.id == *id));
        for page in &pages {
            self.watch(profile, &page.id);
        }
        let schedule = self.schedules.entry(profile.to_owned()).or_default();
        schedule.observe(now, &pages, visible);
        let held = held(profile);
        // The tools of the developer speak to the tab that they are of.
        let inspected = |id: &str| {
            let tools = format!("/devtools/page/{id}");
            pages.iter().any(|page| page.url.ends_with(&tools))
                || docked.iter().any(|(of, _)| of == id)
        };
        let mut done = Vec::new();
        for group in schedule.due(now, &pages, policy, critical) {
            let left: Vec<&String> = group.iter().filter(|id| !gone.contains_key(*id)).collect();
            if left.iter().any(|id| held.contains(*id) || inspected(id)) {
                continue;
            }
            let guard = |id: &str| self.guards.get(&(profile.to_owned(), id.to_owned()));
            if !left
                .iter()
                .all(|id| guard(id).is_some_and(|guard| guard.check().is_ok()))
            {
                continue;
            }
            // Noted before it is done: one that asks for the tab meanwhile loads it again.
            let mut noted = unloaded(profile);
            for page in pages.iter().filter(|page| left.contains(&&page.id)) {
                let unloaded = Unloaded {
                    title: page.title.clone(),
                    url: page.url.clone(),
                };
                noted.insert(page.id.clone(), unloaded);
            }
            if keep(profile, UNLOADED, &noted).is_err() {
                continue;
            }
            for id in left {
                if let Some(guard) = self.guards.remove(&(profile.to_owned(), id.clone())) {
                    guard.unload();
                    done.push(id.clone());
                }
            }
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: &str, opener: Option<&str>, title: &str) -> BrowserTab {
        BrowserTab {
            id: id.to_owned(),
            title: title.to_owned(),
            url: format!("https://{id}.test/"),
            opener: opener.map(str::to_owned),
        }
    }

    const HOUR: Duration = Duration::from_hours(1);

    fn policy() -> Policy {
        Policy::of(None, 0)
    }

    #[test]
    fn the_settings_have_the_defaults_and_bounds_of_orca() {
        let hours = |said| Policy::of(None, said).idle.as_secs() / 3600;
        assert!(policy().enabled);
        assert_eq!([hours(0), hours(1), hours(999)], [4, 1, 168]);
        assert!(!Policy::of(Some(false), 0).enabled);
    }

    #[test]
    fn a_tab_is_due_once_it_was_out_of_view_for_the_hours_of_the_setting() {
        let mut schedule = Schedule::default();
        let pages = [tab("a", None, "A"), tab("b", None, "B")];
        let start = Instant::now();
        schedule.observe(start, &pages, Some("a"));
        let due = |schedule: &Schedule, after| schedule.due(start + after, &pages, policy(), false);
        assert_eq!(
            due(&schedule, Duration::from_secs(4 * 3600 - 1)),
            [] as [Vec<String>; 0]
        );
        assert_eq!(due(&schedule, 4 * HOUR), [["b"]]);
        let off = Policy::of(Some(false), 0);
        assert_eq!(
            schedule.due(start + 5 * HOUR, &pages, off, true),
            [] as [Vec<String>; 0]
        );
        // Looking at it starts the time again.
        schedule.observe(start + HOUR, &pages, Some("b"));
        schedule.observe(start + 2 * HOUR, &pages, Some("a"));
        assert_eq!(due(&schedule, 5 * HOUR), [] as [Vec<String>; 0]);
        assert_eq!(due(&schedule, 6 * HOUR), [["b"]]);
    }

    #[test]
    fn a_tab_that_works_behind_or_is_often_come_back_to_stays() {
        let mut schedule = Schedule::default();
        let start = Instant::now();
        schedule.observe(start, &[tab("a", None, "A"), tab("b", None, "B")], None);
        let pages = [tab("a", None, "(1) A"), tab("b", None, "B")];
        schedule.observe(start + HOUR, &pages, None);
        assert_eq!(
            schedule.due(start + 4 * HOUR, &pages, policy(), false),
            [["b"]]
        );
        for _ in 0..=REVISITS {
            schedule.observe(start, &pages, Some("b"));
            schedule.observe(start, &pages, None);
        }
        assert_eq!(
            schedule.due(start + 9 * HOUR, &pages, policy(), false),
            [] as [Vec<String>; 0]
        );
    }

    #[test]
    fn tabs_that_a_page_opened_go_with_it_and_low_memory_takes_the_oldest_first() {
        let pages = [
            tab("a", None, "A"),
            tab("b", Some("a"), "B"),
            tab("c", None, "C"),
        ];
        let mut schedule = Schedule::default();
        let start = Instant::now();
        // While the opened one is looked at, neither is due.
        schedule.observe(start, &pages, Some("b"));
        assert_eq!(
            schedule.due(start + 4 * HOUR, &pages, policy(), false),
            [["c"]]
        );
        schedule.observe(start + HOUR, &pages, None);
        let soon = start + HOUR + URGENT_HIDDEN;
        assert_eq!(schedule.due(soon, &pages, policy(), true), [["c"]]);
        assert_eq!(
            schedule.due(soon, &pages, policy(), false),
            [] as [Vec<String>; 0]
        );
        assert_eq!(
            schedule.due(start + 5 * HOUR, &pages, policy(), false),
            [vec!["a", "b"], vec!["c"]]
        );
    }

    #[test]
    fn memory_is_critical_at_400_mib_available() {
        let said = |kb: u64| format!("MemTotal: 9 kB\nMemAvailable:   {kb} kB\n");
        assert!(critical(&said(400 * 1024)));
        assert!(!critical(&said(400 * 1024 + 1)));
        assert!(!critical("MemTotal: 9 kB"));
    }

    #[test]
    fn the_browsers_that_run_are_those_that_say_where_they_listen() {
        let root = crate::browser::import::sources::tests::scratch("memory-running");
        let routed = crate::browser::route::directory(&root, "default", "dev");
        let (used, unused) = (root.join("default"), root.join("profile-1"));
        for profile in [&used, &unused, &routed] {
            fs::create_dir_all(profile).expect("directory");
        }
        for profile in [&used, &routed] {
            fs::write(profile.join("DevToolsActivePort"), "1\n/x").expect("written");
        }
        let mut found = running(&root);
        found.sort();
        let mut expected = [used, routed];
        expected.sort();
        assert_eq!(found, expected);
    }

    #[test]
    fn a_tab_an_agent_used_is_held_and_nothing_is_kept_of_a_browser_that_ended() {
        let profile = crate::browser::import::sources::tests::scratch("memory-held");
        hold(&profile, "a");
        assert_eq!(held(&profile), BTreeSet::from(["a".to_owned()]));
        forget(&profile);
        assert_eq!(held(&profile), BTreeSet::new());
    }
}

/// What is asked of a real browser.
#[cfg(test)]
mod browser_tests {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::net::TcpListener;

    use serde_json::json;

    use super::*;
    use crate::browser::import::sources::tests::scratch;
    use guard::Kept;

    /// A site with a field, a form that is sent with POST, and a page that plays a tone when told.
    fn site() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let address = listener.local_addr().expect("address");
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream);
                    let mut first = String::new();
                    let mut length = 0;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if let Some(said) = line.to_lowercase().strip_prefix("content-length:") {
                            length = said.trim().parse().unwrap_or(0);
                        }
                        if first.is_empty() {
                            first = line;
                        }
                    }
                    let mut body = vec![0; length];
                    let _ = reader.read_exact(&mut body);
                    let path = first.split_whitespace().nth(1).unwrap_or_default();
                    let page = format!(
                        "<!doctype html><title>{path}</title><form method=post action=/sent>\
                         <input id=field name=a><button id=send>Send</button></form>\
                         <iframe src=\"data:text/html,<input id=inner>\"></iframe>"
                    );
                    let answer = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                         Connection: close\r\n\r\n{page}",
                        page.len()
                    );
                    let _ = reader.get_mut().write_all(answer.as_bytes());
                });
            }
        });
        format!("http://{address}")
    }

    struct Ended(std::process::Child);

    impl Drop for Ended {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn open(session: &mut Session, url: &str) -> String {
        session.open_page().expect("a tab");
        session.navigate(url).expect("loaded");
        session.shown()
    }

    /// Type into a tab and into the frame of another, send the form of one and play a tone in one.
    fn use_the_pages(session: &mut Session, [typed, framed, posted, sounding]: [&str; 4]) {
        session.show(typed).expect("shown");
        session
            .evaluate("document.getElementById('field').focus()")
            .expect("focused");
        session.insert("half a letter").expect("typed");
        // A frame of an origin of its own.
        session.show(framed).expect("shown");
        let at = session
            .evaluate("(r => [r.x + 20, r.y + 20])(document.querySelector('iframe').getBoundingClientRect())")
            .expect("there");
        #[allow(clippy::cast_possible_truncation)]
        let of = |at: &serde_json::Value| at.as_f64().expect("a number") as f32;
        session.press(of(&at[0]), of(&at[1]), 1).expect("pressed");
        session.insert("in the frame").expect("typed");
        session.show(posted).expect("shown");
        session
            .evaluate("document.querySelector('form').submit()")
            .expect("sent");
        std::thread::sleep(Duration::from_secs(1));
        session.show(sounding).expect("shown");
        let played = json!({ "userGesture": true, "awaitPromise": true, "expression":
            "(async () => { const c = new AudioContext(); const o = c.createOscillator(); \
             o.connect(c.destination); o.start(); await c.resume(); window.tone = c; return c.state })()" });
        session.call("Runtime.evaluate", &played).expect("played");
        std::thread::sleep(Duration::from_secs(1));
    }

    /// Run by hand: it starts the browser that `ORCXIDE_REAL_CHROMIUM` names, in a temporary home.
    #[test]
    #[ignore = "starts a real browser"]
    fn a_real_browser_unloads_the_tabs_that_lose_nothing_and_loads_them_again() {
        let program = std::env::var("ORCXIDE_REAL_CHROMIUM").expect("a browser is named");
        let root = scratch("real-memory");
        let profile = root.join("profile");
        let browser = std::process::Command::new(program)
            .env("HOME", root.join("home"))
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--headless=new",
                "--remote-debugging-port=0",
                "--password-store=basic",
                "--no-first-run",
                "--process-per-tab",
                "about:blank",
            ])
            .spawn()
            .expect("a browser");
        // Also when a check fails, so that none is left behind.
        let _browser = Ended(browser);
        let started = Instant::now();
        while !fs::read_to_string(profile.join("DevToolsActivePort"))
            .is_ok_and(|said| said.trim().contains('\n'))
        {
            assert!(started.elapsed().as_secs() < 30, "no browser");
            std::thread::sleep(Duration::from_millis(100));
        }
        let site = site();
        let mut session = Session::connect(&profile).expect("a session");
        let clean = open(&mut session, &format!("{site}/one"));
        session.navigate(&format!("{site}/clean")).expect("loaded");
        let typed = open(&mut session, &format!("{site}/typed"));
        let framed = open(&mut session, &format!("{site}/framed"));
        let posted = open(&mut session, &format!("{site}/form"));
        let sounding = open(&mut session, &format!("{site}/sound"));
        let mut keeper = Keeper::default();
        for id in [&clean, &typed, &framed, &posted, &sounding] {
            keeper.watch(&profile, id);
        }
        use_the_pages(&mut session, [&typed, &framed, &posted, &sounding]);
        let check =
            |keeper: &Keeper, id: &str| keeper.guards[&(profile.clone(), id.to_owned())].check();
        assert_eq!(check(&keeper, &clean), Ok(()));
        assert_eq!(check(&keeper, &typed), Err(Kept::Edits));
        assert_eq!(check(&keeper, &framed), Err(Kept::Edits));
        assert_eq!(check(&keeper, &posted), Err(Kept::Post));
        assert_eq!(check(&keeper, &sounding), Err(Kept::Audio));
        // One that was posted before anything listened is known by the history.
        let mut late = Keeper::default();
        late.watch(&profile, &posted);
        assert_eq!(check(&late, &posted), Err(Kept::Post));
        drop(late);
        let visible = session.pages().expect("tabs");
        let visible = visible.iter().find(|page| page.url == "about:blank");
        let visible = visible.expect("the first tab").id.clone();
        let start = Instant::now();
        let policy = Policy::of(None, 1);
        let first = keeper.tick(start, &profile, Some(&visible), policy, false);
        assert_eq!(first, [] as [String; 0]);
        let later = start + Duration::from_hours(2);
        let gone = keeper.tick(later, &profile, Some(&visible), policy, false);
        assert_eq!(gone, std::slice::from_ref(&clean));
        std::thread::sleep(Duration::from_secs(1));
        // It is listed as what it was, and the others keep what they had.
        let listed = session.pages().expect("tabs");
        let found = listed.iter().find(|page| page.id == clean).expect("kept");
        assert_eq!(
            (&*found.title, &*found.url),
            ("/clean", &*format!("{site}/clean"))
        );
        session.show(&typed).expect("shown");
        let value = session.evaluate("document.getElementById('field').value");
        assert_eq!(value.expect("told"), "half a letter");
        // Showing it loads it again, with its history.
        session.show(&clean).expect("shown");
        assert_eq!(
            session.evaluate("location.pathname").expect("told"),
            "/clean"
        );
        assert!(unloaded(&profile).is_empty());
        session.go(-1).expect("back");
        assert_eq!(session.evaluate("location.pathname").expect("told"), "/one");
    }
}
