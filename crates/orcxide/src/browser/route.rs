//! The browser of an SSH workspace goes through its SSH host, as in Orca: its pages, their names and `localhost` are
//! those of the host. It is a Chromium of its own for each host and profile, so that what was signed in to stays apart
//! and lasts, and all it sends goes to a proxy that only leads to the host.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7:
//! `src/main/browser/routing/local-host-partitions/local-ssh-browser-route.ts`, `local-ssh-browser-partitions.ts`,
//! `src/main/browser/routing/sessions/browser-route-session-policy.ts` (loopback goes through too, and the route is
//! proven before a page is loaded), `src/main/browser/network/egress/browser-route-webrtc-policy.ts` and
//! `src/main/browser/network/execution-routes/ssh-browser-egress-probe.ts`. Going through a relay on a host that
//! refuses to forward is as in its `ssh-browser-network-execution-route.ts`, commit ac959917bc5a.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::Session;
use crate::i18n::tr;
use crate::remotes::{Reach, clean};

/// The file of the profile of a routed browser that says how it was started, and by whom.
const RUNNING: &str = "orcxide-route.json";

/// The directory, among the profiles, of those that go through hosts. A dot keeps it from being one of them.
pub(super) const HOSTS: &str = "ssh.hosts";

/// A name that only the proxy of a route answers: `.invalid` is no name anywhere else.
pub const PROBE_HOST: &str = "orcxide-route-probe.invalid";

/// What the proxy answers there.
pub const PROBE_SAID: &str = "orcxide-route";

/// How long the host is waited for.
const PATIENCE: Duration = Duration::from_secs(30);

/// How the browser of an SSH workspace gets to its host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    /// What the host is called in the window.
    pub host: String,
    pub ssh: PathBuf,
    pub options: Vec<String>,
    pub destination: String,
    /// The command of the host that carries the connections, for a host that refuses to forward them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
}

impl Route {
    pub fn new(host: &str, ssh: PathBuf, reach: Reach) -> Self {
        Self {
            host: host.to_owned(),
            ssh,
            options: reach.options,
            destination: reach.destination,
            relay: None,
        }
    }

    pub fn reach(&self) -> Reach {
        Reach {
            options: self.options.clone(),
            sshfs_options: Vec::new(),
            destination: self.destination.clone(),
        }
    }
}

/// The routes that go through a relay on their host: the command, by destination and options of `ssh`.
static RELAYED: Mutex<BTreeMap<(String, Vec<String>), String>> = Mutex::new(BTreeMap::new());

fn relayed() -> MutexGuard<'static, BTreeMap<(String, Vec<String>), String>> {
    RELAYED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keep how the host of `route` is reached: through `relay`, or by forwarding when there is none.
pub fn keep_relay(route: &Route, relay: Option<String>) {
    let key = (route.destination.clone(), route.options.clone());
    match relay {
        Some(relay) => relayed().insert(key, relay),
        None => relayed().remove(&key),
    };
}

/// `route` as its host was last found to take it.
pub fn as_found(route: &Route) -> Route {
    let key = (route.destination.clone(), route.options.clone());
    Route {
        relay: relayed().get(&key).cloned(),
        ..route.clone()
    }
}

/// Why pages cannot go through the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The server of the host refuses to forward.
    ForwardingBlocked,
    /// The host is not reached, with what `ssh` said.
    SshUnavailable(String),
    /// Anything else.
    Failed(String),
}

/// The name of the directory of a host: what it is called, as far as a file may be called so, and what tells it from
/// others.
fn host_name(host: &str) -> String {
    let plain: String = host
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    let mut name = format!("{plain}-");
    for byte in Sha256::digest(host.as_bytes()).iter().take(8) {
        // Writing to a string does not fail.
        let _ = write!(name, "{byte:02x}");
    }
    name
}

/// The directory of the profile `id` as it goes through `host`, among the profiles of `root`.
pub fn directory(root: &Path, id: &str, host: &str) -> PathBuf {
    root.join(HOSTS).join(id).join(host_name(host))
}

/// Whether `profile` is the directory of a browser that goes through a host.
pub fn is_routed(profile: &Path) -> bool {
    profile
        .ancestors()
        .any(|at| at.file_name().is_some_and(|name| name == HOSTS))
}

/// The directories there are of the profile `id`, one for each host.
pub fn of_profile(root: &Path, id: &str) -> Vec<PathBuf> {
    let entries = fs::read_dir(root.join(HOSTS).join(id));
    let entries = entries.into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).collect()
}

/// The directories there are of `host`, one for each profile.
pub fn of_host(root: &Path, host: &str) -> Vec<PathBuf> {
    let name = host_name(host);
    let entries = fs::read_dir(root.join(HOSTS))
        .into_iter()
        .flatten()
        .flatten();
    entries
        .map(|entry| entry.path().join(&name))
        .filter(|directory| directory.is_dir())
        .collect()
}

/// What a Chromium is started with so that all of it goes to the proxy at `port` of this computer.
pub fn arguments(port: u16) -> Vec<String> {
    vec![
        format!("--proxy-server=socks5://127.0.0.1:{port}"),
        // Chromium would keep loopback and link-local addresses to itself: they are the host's.
        "--proxy-bypass-list=<-loopback>".to_owned(),
        // With a SOCKS proxy Chromium asks this computer for no name, whatever wants one; a flag that says so again
        // puts a bar of warning on every window.
        // What goes over UDP does not go through SOCKS: WebRTC and QUIC are not to go past it.
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned(),
        "--webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned(),
        "--disable-quic".to_owned(),
    ]
}

/// What the guard of a routed browser says of itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Running {
    pub route: Route,
    pub port: u16,
    pub guard: u32,
    /// With the number, what tells the guard from a later process of that number.
    pub started: u64,
}

impl Running {
    pub fn keep(&self, profile: &Path) -> Result<(), String> {
        let written = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        fs::write(profile.join(RUNNING), written).map_err(|error| error.to_string())
    }

    pub fn read(profile: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(profile.join(RUNNING)).ok()?).ok()
    }

    /// Whether the guard, and with it the proxy, is still there.
    fn lives(&self) -> bool {
        super::owner::started(self.guard) == Some(self.started)
    }
}

/// Have the browser of `profile` run through `route`, and be sure that it does: one that runs otherwise, or whose
/// proxy is gone, is closed first.
pub fn ensure(profile: &Path, program: Option<&str>, route: &Route) -> Result<(), String> {
    if Session::connect(profile).is_ok() {
        if Running::read(profile).is_some_and(|running| running.lives() && running.route == *route)
        {
            return Ok(());
        }
        super::profiles::close(profile);
        if Session::connect(profile).is_ok() {
            return Err(tr("SSH browser routing unavailable").to_owned());
        }
    }
    let _ = fs::remove_file(profile.join(RUNNING));
    super::start(profile, program, Some(route))?;
    let proven = Running::read(profile)
        .ok_or_else(|| tr("SSH browser routing unavailable").to_owned())
        .and_then(|running| verify(&mut Session::connect(profile)?, running.port));
    if proven.is_err() {
        super::profiles::close(profile);
    }
    proven
}

/// Load what only the proxy answers, by a name and at a loopback address: a browser that a policy of the system, say,
/// sends another way gets neither.
fn verify(session: &mut Session, port: u16) -> Result<(), String> {
    let urls = [
        format!("http://127.0.0.1:{port}/"),
        format!("http://{PROBE_HOST}/"),
    ];
    for url in urls {
        let made = session.of_browser("Target.createTarget", &json!({ "url": "about:blank" }))?;
        let id = made["targetId"].clone();
        let said = session.on_target(&id, |session| {
            session.navigate(&url)?;
            session.evaluate("document.body.innerText")
        });
        let closed = session.of_browser("Target.closeTarget", &json!({ "targetId": id }));
        if said? != PROBE_SAID {
            return Err(tr("SSH browser routing unavailable").to_owned());
        }
        closed?;
    }
    Ok(())
}

/// Ask whether the host is reached and forwards: its own `ssh` server is reached through it, which says its name.
pub fn probe(route: &Route) -> Result<(), Problem> {
    let said = route
        .reach()
        .run(&route.ssh, r#"echo "$SSH_CONNECTION""#)
        .map_err(Problem::SshUnavailable)?;
    let said = String::from_utf8_lossy(&said);
    // The address and port the connection came from, and those it came to.
    let mut words = said.split_whitespace().skip(2);
    let (Some(address), Some(port)) = (
        words.next(),
        words.next().and_then(|w| w.parse::<u16>().ok()),
    ) else {
        return Err(Problem::Failed(clean(said.trim())));
    };
    let to = if address.contains(':') {
        format!("[{address}]:{port}")
    } else {
        format!("{address}:{port}")
    };
    let mut ssh = Command::new(&route.ssh)
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ControlMaster=no",
            "-o",
            "ConnectTimeout=10",
        ])
        .args(&route.options)
        .args(["-W", &to, "--", &route.destination])
        // Held open, so that `ssh` does not end before the server has spoken.
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| Problem::SshUnavailable(format!("ssh: {error}")))?;
    let (Some(mut from), Some(mut errors)) = (ssh.stdout.take(), ssh.stderr.take()) else {
        return Err(Problem::Failed("ssh".to_owned()));
    };
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        let mut greeting = [0; 4];
        let _ = tell.send(from.read_exact(&mut greeting).map(|()| greeting));
    });
    let greeting = told.recv_timeout(PATIENCE);
    let _ = ssh.kill();
    let _ = ssh.wait();
    if matches!(greeting, Ok(Ok(greeting)) if &greeting == b"SSH-") {
        return Ok(());
    }
    let mut said = String::new();
    // What it said is for the reader; without it the refusal is still known.
    let _ = errors.read_to_string(&mut said);
    // Only the answer of the server to the request counts: the host was reached just before.
    let refused = ["open failed", "forwarding failed", "refused by peer"];
    if refused.iter().any(|words| said.contains(words)) {
        Err(Problem::ForwardingBlocked)
    } else {
        Err(Problem::SshUnavailable(clean(said.trim())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::tests::stand_in;

    #[test]
    fn all_of_a_routed_browser_goes_to_the_proxy() {
        let said = arguments(4321);
        for wanted in [
            "--proxy-server=socks5://127.0.0.1:4321",
            "--proxy-bypass-list=<-loopback>",
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
            "--disable-quic",
        ] {
            assert!(said.iter().any(|argument| argument == wanted), "{wanted}");
        }
    }

    #[test]
    fn each_host_and_profile_has_a_browser_of_its_own() {
        let root = Path::new("/d/browser");
        let a = directory(root, "default", "me@a.example");
        assert!(a.starts_with("/d/browser/ssh.hosts/default"));
        assert_ne!(a, directory(root, "default", "me@b.example"));
        assert_ne!(a, directory(root, "profile-1", "me@a.example"));
        // What does not differ in the characters that are kept still differs.
        assert_ne!(
            directory(root, "default", "a/b"),
            directory(root, "default", "ab")
        );
        assert!(is_routed(&a) && !is_routed(Path::new("/d/browser/default")));
        // It is no profile of the list.
        assert!(!crate::browser::profiles::plain(HOSTS));
    }

    #[test]
    fn a_routed_browser_is_not_started_without_its_route() {
        let profile = std::env::temp_dir()
            .join(format!("orcxide-route-none-{}", std::process::id()))
            .join(HOSTS)
            .join("default/h");
        assert!(crate::browser::start(&profile, Some("true"), None).is_err());
        assert!(!profile.exists());
    }

    /// What the browser answers while it is made to load what only the proxy answers.
    fn answers(body: &str) -> Vec<serde_json::Value> {
        vec![
            json!({ "targetId": "t" }),
            json!({ "sessionId": "s" }),
            json!({}),
            json!({ "result": { "value": "complete" } }),
            json!({ "result": { "value": body } }),
            json!({}),
        ]
    }

    #[test]
    fn a_route_is_proven_by_what_only_the_proxy_answers() {
        let both = [answers(PROBE_SAID), answers(PROBE_SAID)].concat();
        let (profile, browser) = stand_in("route-proven", both);
        let mut session = Session::connect(&profile).expect("connect");
        verify(&mut session, 7).expect("proven");
        let asked = browser.join().expect("the stand-in");
        assert_eq!(asked[2]["params"]["url"], "http://127.0.0.1:7/");
        assert_eq!(asked[8]["params"]["url"], format!("http://{PROBE_HOST}/"));
        let _ = fs::remove_dir_all(&profile);
    }

    #[test]
    fn a_browser_that_goes_another_way_is_not_taken() {
        // As when a policy of the system gave the loopback address to this computer.
        let (profile, browser) = stand_in("route-other", answers("something else"));
        let mut session = Session::connect(&profile).expect("connect");
        assert!(verify(&mut session, 7).is_err());
        browser.join().expect("the stand-in");
        let _ = fs::remove_dir_all(&profile);
    }
}
