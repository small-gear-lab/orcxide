//! Who a browser is run for, and its end with them, as the browser of Orca ends with its app: it is the child of
//! `orcxide __browser-guard`, which closes it once none of its holders is left.
//!
//! A holder is the window, or for a command line the leader of the terminal session the command came from: the shell
//! of a terminal, or the agent of one. Both are told apart by `/proc`, so this is for Linux.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant, SystemTime};

use serde_json::json;

use super::extensions::loader::{self, Loader};
use super::route::{self, Route, Running};
use super::{Session, socks};

/// The word that starts the guard; no user types it.
pub const COMMAND: &str = "__browser-guard";

/// Before the profile, the word that says that the browser goes through an SSH host, and how, as JSON.
pub const ROUTE: &str = "--route";

/// Before the profile, the word that says that the browser is to load the extensions of the profile.
pub const EXTENSIONS: &str = "--extensions";

/// The directory of the profile with a file for each holder, named by its process and saying when that started.
const HOLDERS: &str = "orcxide-holders";

/// The file of the profile that was written by a command with no terminal to hold the browser.
const UNHELD: &str = "orcxide-used";

/// How long the guard goes on, and how often it looks.
#[derive(Debug, Clone, Copy)]
struct Patience {
    /// From its start: the one who asked for the browser connects in this time.
    start: Duration,
    /// After the last command that nothing holds the browser for.
    unheld: Duration,
    /// How long the browser is given to close itself before it is stopped.
    close: Duration,
    poll: Duration,
}

const PATIENCE: Patience = Patience {
    start: Duration::from_secs(10),
    unheld: Duration::from_mins(10),
    close: Duration::from_secs(5),
    poll: Duration::from_millis(500),
};

/// What `/proc/<pid>/stat` says of a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Process {
    /// Ended, and only waiting to be read by its parent.
    ended: bool,
    parent: u32,
    session: u32,
    terminal: i32,
    /// With the number, what tells it apart from a later process of that number.
    started: u64,
}

fn read(stat: &str) -> Option<Process> {
    // The name is in parentheses and may hold anything.
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    Some(Process {
        ended: matches!(*fields.first()?, "Z" | "X"),
        parent: fields.get(1)?.parse().ok()?,
        session: fields.get(3)?.parse().ok()?,
        terminal: fields.get(4)?.parse().ok()?,
        started: fields.get(19)?.parse().ok()?,
    })
}

fn process(id: u32) -> Option<Process> {
    read(&fs::read_to_string(format!("/proc/{id}/stat")).ok()?)
}

/// The holder of what the process `own` asks for: the leader of the session of the nearest of it and its parents that
/// has a terminal. Agents run their commands with none, each in a session of its own that ends with the command.
fn terminal_leader(own: u32, process: impl Fn(u32) -> Option<Process>) -> Option<u32> {
    let mut id = own;
    // No tree of processes is this deep; a loop made by numbers that were used again ends here.
    for _ in 0..64 {
        let found = process(id)?;
        if found.terminal != 0 {
            let leader = found.session;
            // A command that leads its own terminal ends with it, and holds nothing.
            return (leader != own && process(leader).is_some()).then_some(leader);
        }
        id = found.parent;
        if id <= 1 {
            break;
        }
    }
    None
}

/// When the process `id` started, while it runs.
pub(super) fn started(id: u32) -> Option<u64> {
    process(id)
        .filter(|found| !found.ended)
        .map(|found| found.started)
}

fn hold(profile: &Path, id: u32) -> std::io::Result<()> {
    let Some(found) = process(id) else {
        return Ok(());
    };
    let holders = profile.join(HOLDERS);
    fs::create_dir_all(&holders)?;
    fs::write(holders.join(id.to_string()), found.started.to_string())
}

/// The window keeps the browser of `profile` for as long as it runs.
pub fn held_by_this_process(profile: &Path) -> Result<(), String> {
    hold(profile, std::process::id()).map_err(|error| error.to_string())
}

/// A command keeps the browser of `profile` for the terminal it came from. With none, the browser is kept for a while
/// after the last command.
pub fn held_by_command_line(profile: &Path) -> Result<(), String> {
    let held = terminal_leader(std::process::id(), process).map_or_else(
        || fs::create_dir_all(profile).and_then(|()| fs::write(profile.join(UNHELD), "")),
        |leader| hold(profile, leader),
    );
    held.map_err(|error| error.to_string())
}

/// Whether a holder of `profile` still runs. What is kept of those that do not is removed.
fn is_held(profile: &Path) -> bool {
    let mut held = false;
    for entry in fs::read_dir(profile.join(HOLDERS))
        .into_iter()
        .flatten()
        .flatten()
    {
        let started = fs::read_to_string(entry.path()).unwrap_or_default();
        let found = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
            .and_then(process);
        if found.is_some_and(|found| !found.ended && found.started.to_string() == started) {
            held = true;
        } else if !started.is_empty() {
            // Nothing is lost when it cannot be removed: it holds nothing. One that is being written is empty.
            let _ = fs::remove_file(entry.path());
        }
    }
    held
}

fn used_within(profile: &Path, time: Duration) -> bool {
    fs::metadata(profile.join(UNHELD))
        .and_then(|found| found.modified())
        .is_ok_and(|at| {
            SystemTime::now()
                .duration_since(at)
                .is_ok_and(|age| age < time)
        })
}

/// Ask the browser to close, which has it write what it keeps, and stop it when it does not.
fn close(browser: &mut Child, profile: &Path, patience: Duration) {
    if let Ok(mut session) = Session::connect(profile) {
        // It may be gone before it answers.
        let _ = session.within(patience, |session| {
            session.call("Browser.close", &json!({}))
        });
    }
    let deadline = Instant::now() + patience;
    while Instant::now() < deadline {
        if !matches!(browser.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // The child of this process, which was not waited for: the number is still its own.
    let _ = browser.kill();
    let _ = browser.wait();
}

/// Stay with `browser` until it ends, or end it once nobody holds it, and keep its extensions as the profile says.
fn keep(mut browser: Child, profile: &Path, patience: Patience, mut extensions: Option<Loader>) {
    let start = Instant::now();
    loop {
        if !matches!(browser.try_wait(), Ok(None)) {
            return;
        }
        if let Some(extensions) = &mut extensions {
            extensions.bring_up_to_date();
        }
        // All three, so that the holders that ended are forgotten also while the browser is young.
        let held = is_held(profile);
        if !held && start.elapsed() >= patience.start && !used_within(profile, patience.unheld) {
            return close(&mut browser, profile, patience.close);
        }
        std::thread::sleep(patience.poll);
    }
}

/// Make the shared connection that the connections of the proxy go over, if there is none yet: without it each would
/// sign in on its own, and a server refuses many of those at once. Without it they still go to the host.
fn share(route: &Route) {
    if !route.options.iter().any(|o| o.starts_with("ControlPath=")) {
        return;
    }
    // The connection that stays keeps what it was given to write to: `quiet` gives it nothing of the starter's.
    // When it cannot be made, each connection of the proxy asks the host and fails there.
    let _ = quiet(
        Command::new(&route.ssh)
            .args(["-o", "ControlMaster=auto", "-o", "BatchMode=yes"])
            .args(["-o", "ConnectTimeout=10"])
            .args(&route.options)
            .args(["--", &route.destination, "true"]),
    )
    .status();
}

/// Open the proxy of the route that is `written`, for the browser of `profile`, and give what the browser is started
/// with to use it. The proxy lasts as long as this process, which is as long as the browser.
fn routed(profile: &Path, written: &str) -> Result<Vec<String>, String> {
    let route: Route = serde_json::from_str(written).map_err(|error| error.to_string())?;
    share(&route);
    let port =
        socks::serve(route.clone(), profile.to_owned()).map_err(|error| error.to_string())?;
    let guard = std::process::id();
    let started = started(guard).ok_or("/proc")?;
    Running {
        route,
        port,
        guard,
        started,
    }
    .keep(profile)?;
    Ok(route::arguments(port))
}

/// `orcxide __browser-guard [--route JSON] [--extensions] PROFILE PROGRAM ARGUMENT...`: run the browser and be its
/// owner.
pub fn guard(words: impl Iterator<Item = String>) -> ExitCode {
    let mut words = words.peekable();
    let route = words
        .next_if(|word| word == ROUTE)
        .and_then(|_| words.next());
    let extensions = words.next_if(|word| word == EXTENSIONS).is_some();
    let (Some(profile), Some(program)) = (words.next().map(PathBuf::from), words.next()) else {
        return ExitCode::FAILURE;
    };
    // A browser that is to go through a host is not started when it cannot.
    let through = route.map_or_else(|| Ok(Vec::new()), |written| routed(&profile, &written));
    let started = through.and_then(|through| {
        let mut command = if extensions {
            loader::command(&program)
        } else {
            Command::new(&program)
        };
        command.args(words).args(through);
        let command = quiet(&mut command);
        if extensions {
            Loader::piped(command);
        }
        command.spawn().map_err(|error| error.to_string())
    });
    match started {
        Ok(mut browser) => {
            let loader = extensions
                .then(|| Loader::of(&mut browser, &profile))
                .flatten();
            keep(browser, &profile, PATIENCE, loader);
            ExitCode::SUCCESS
        }
        Err(error) => {
            // The one who started the guard reads this; with that gone nothing can be done.
            let _ = writeln!(std::io::stderr(), "{error}");
            ExitCode::FAILURE
        }
    }
}

/// Nothing of it goes to the terminal, and what is typed there to end a program does not reach it.
pub(super) fn quiet(command: &mut Command) -> &mut Command {
    std::os::unix::process::CommandExt::process_group(command, 0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::tests::stand_in;

    const QUICK: Patience = Patience {
        start: Duration::ZERO,
        unheld: Duration::from_secs(60),
        close: Duration::from_millis(200),
        poll: Duration::from_millis(10),
    };

    fn profile(name: &str) -> PathBuf {
        let profile =
            std::env::temp_dir().join(format!("orcxide-owner-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profile);
        fs::create_dir_all(&profile).expect("directory");
        profile
    }

    /// A program that goes on, for a browser or for a holder.
    fn lasting() -> Child {
        quiet(Command::new("sleep").arg("60"))
            .spawn()
            .expect("sleep")
    }

    fn runs(id: u32) -> bool {
        process(id).is_some_and(|found| !found.ended)
    }

    #[test]
    fn the_browser_ends_when_its_last_holder_has_ended() {
        let profile = profile("last");
        let (mut first, mut second) = (lasting(), lasting());
        hold(&profile, first.id()).expect("held");
        hold(&profile, second.id()).expect("held");
        let browser = lasting();
        let id = browser.id();
        let kept = profile.clone();
        let guard = std::thread::spawn(move || keep(browser, &kept, QUICK, None));

        first.kill().expect("kill");
        first.wait().expect("wait");
        std::thread::sleep(Duration::from_millis(100));
        assert!(runs(id), "one holder is left");

        second.kill().expect("kill");
        second.wait().expect("wait");
        guard.join().expect("guard");
        assert!(!runs(id));
        assert_eq!(
            fs::read_dir(profile.join(HOLDERS)).expect("read").count(),
            0
        );
        fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn a_browser_that_nothing_holds_is_asked_to_close() {
        let (profile, browser_said) = stand_in("owner-close", vec![json!({})]);
        let browser = lasting();
        let id = browser.id();
        keep(browser, &profile, QUICK, None);
        assert_eq!(
            browser_said.join().expect("asked")[0]["method"],
            "Browser.close"
        );
        // The stand-in did not end: it was stopped.
        assert!(!runs(id));
        fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn a_command_without_a_terminal_keeps_the_browser_for_a_while() {
        let profile = profile("unheld");
        fs::write(profile.join(UNHELD), "").expect("write");
        assert!(used_within(&profile, Duration::from_secs(60)));
        assert!(!used_within(&profile, Duration::ZERO));
        let browser = lasting();
        let id = browser.id();
        let patience = Patience {
            unheld: Duration::from_millis(300),
            ..QUICK
        };
        let start = Instant::now();
        keep(browser, &profile, patience, None);
        // Not before the time of the last command is past. The file was written just before.
        assert!(start.elapsed() > Duration::from_millis(100));
        assert!(!runs(id));
        fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn the_guard_ends_with_a_browser_that_ends() {
        let profile = profile("gone");
        hold(&profile, std::process::id()).expect("held");
        let browser = quiet(&mut Command::new("true")).spawn().expect("true");
        keep(browser, &profile, QUICK, None);
        fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn a_number_that_was_used_again_holds_nothing() {
        let profile = profile("again");
        fs::create_dir_all(profile.join(HOLDERS)).expect("directory");
        let own = std::process::id().to_string();
        fs::write(profile.join(HOLDERS).join(own), "1").expect("write");
        assert!(!is_held(&profile));
        fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn a_command_is_held_for_the_terminal_it_came_from() {
        let stat = "7 (a ) b) S 3 7 5 34816 7 0 0 0 0 0 0 0 0 0 20 0 1 0 4242 0";
        assert_eq!(
            read(stat),
            Some(Process {
                ended: false,
                parent: 3,
                session: 5,
                terminal: 34816,
                started: 4242
            })
        );
        // An agent (20) of the shell (10) of a terminal runs `sh` (30), in a session of its own, which runs the
        // command (40). Another (50) has no terminal anywhere above it.
        let tree = |id| {
            let (parent, session, terminal) = match id {
                10 => (1, 10, 5),
                20 => (10, 10, 5),
                30 => (20, 30, 0),
                40 => (30, 30, 0),
                50 => (1, 50, 0),
                _ => return None,
            };
            Some(Process {
                ended: false,
                parent,
                session,
                terminal,
                started: 1,
            })
        };
        assert_eq!(terminal_leader(40, tree), Some(10));
        assert_eq!(terminal_leader(20, tree), Some(10));
        assert_eq!(terminal_leader(50, tree), None);
        assert_eq!(terminal_leader(10, tree), None);
    }
}
