//! The services of Settings: whether each is connected, the sign-ins of Linear and Jira that the window keeps (their
//! tokens in the keyring), and what is left of the API budgets of GitHub and GitLab.
//!
//! The states, the words and the budgets follow Orca (<https://github.com/stablyai/orca>, commit 482c3f7633df):
//! src/renderer/src/components/integrations/, src/main/github/api/rate-limit.ts and
//! src/main/gitlab/requests/gitlab-auth-and-rate-limit.ts.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use orcxide_core::{Places, SecretTools};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::github::Gh;
use crate::github::trackers::{self, Tracker};
use crate::i18n::{tr, trf};

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jira {
    pub url: String,
    pub email: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    /// A Jira Server or Data Center.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub server: bool,
    /// Where a scoped token of Jira Cloud is asked: the site of Atlassian's gateway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<String>,
}

/// The address of a site as it was typed, as Orca's `normalizeJiraSiteUrl` makes it.
pub fn site_url(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let whole = if typed.contains("://") {
        typed.to_owned()
    } else {
        format!("https://{typed}")
    };
    let (scheme, rest) = whole.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let rest = rest.split(['?', '#']).next()?.trim_end_matches('/');
    let authority = rest.split('/').next()?;
    let fits = matches!(scheme.as_str(), "http" | "https")
        && !authority.is_empty()
        && !authority.contains('@')
        && !rest.contains(|c: char| c.is_whitespace() || c.is_control());
    fits.then(|| format!("{scheme}://{rest}"))
}

/// Whether the site is one of Atlassian's own, which is Cloud whatever was chosen.
pub fn is_cloud_site(url: &str) -> bool {
    let host = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split(['/', ':'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    host.ends_with(".atlassian.net") || host.ends_with(".jira.com")
}

/// Why Jira did not say who the token is of, in Orca's words.
fn refusal(error: &str, url: &str) -> String {
    let at = url.split_once("://").map_or(url, |(_, rest)| rest);
    if error.contains("error: 401") {
        trf(
            "Jira rejected the credential at {} (HTTP 401). Check the account email, token expiry, and access to this site.",
            &[at],
        )
    } else if error.contains("error: 403") {
        trf(
            "Jira denied access at {} (HTTP 403). Check account permissions and API token scopes.",
            &[at],
        )
    } else {
        trf(
            "Could not reach {}. Check the connection, proxy, and Jira site URL. {}",
            &[at, error],
        )
    }
}

fn jira_viewer(jira: &Jira) -> Result<String, String> {
    let env = layered(
        |_| None,
        Stored {
            jira: Some(jira.clone()),
            ..Stored::default()
        },
    );
    let service = trackers::configured(Tracker::Jira, &env)?;
    let url = service.url("/rest/api/3/myself");
    let answer =
        trackers::ask(&service, "GET", &url, None).map_err(|error| refusal(&error, &url))?;
    trackers::account_id(&answer)
        .map(str::to_owned)
        .ok_or_else(|| tr("Jira did not return an account identity.").to_owned())
}

/// The site of the gateway for a site of Jira Cloud, as Orca's `resolveJiraGatewayBaseUrl`.
fn gateway_of(site: &str) -> Result<String, String> {
    let url = format!("{site}/_edge/tenant_info");
    let asked = trackers::configured(Tracker::Jira, &|name| match name {
        "ORCXIDE_JIRA_URL" => Some(site.to_owned()),
        "ORCXIDE_JIRA_AUTH_TYPE" => Some("server".to_owned()),
        // Nothing of the sign-in goes there.
        "ORCXIDE_JIRA_API_TOKEN" => Some(String::new()),
        _ => None,
    })?;
    let answer = trackers::ask(&asked, "GET", &url, None)
        .map_err(|_| {
            tr("Could not resolve a valid Atlassian cloud ID. Check the Jira Cloud site URL and connection.").to_owned()
        })?;
    let id = answer["cloudId"].as_str().unwrap_or_default();
    let url = format!("https://api.atlassian.com/ex/jira/{id}");
    trackers::is_gateway(&url)
        .then_some(url)
        .ok_or_else(|| tr("The site did not report a valid Atlassian cloud ID.").to_owned())
}

/// Ask Jira who the sign-in is of, and give it as it is to be kept. A scoped token of Cloud is refused by the site
/// itself and asked at the gateway, as in Orca.
pub fn verify_jira(mut jira: Jira) -> Result<Jira, String> {
    jira.gateway = None;
    let mut at_site = None;
    if jira.server || !jira.email.is_empty() {
        match jira_viewer(&jira) {
            Ok(_) => return Ok(jira),
            Err(problem) if jira.server || !problem.contains("HTTP 401") => return Err(problem),
            Err(problem) => at_site = Some(problem),
        }
    }
    let told = |problem: String| match &at_site {
        Some(first) => trf("{} Gateway check: {}", &[first, &problem]),
        None => problem,
    };
    jira.gateway = Some(gateway_of(&jira.url).map_err(told)?);
    jira_viewer(&jira).map_err(told)?;
    Ok(jira)
}

/// The sign-ins of the trackers. In the file, a token that is in the keyring is left out and its tracker is named in
/// `keyring`; a token that is still in the file is one that could not be moved there. It is not `Debug`, so that it is
/// never written to a log.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linear: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jira: Option<Jira>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    keyring: Vec<String>,
}

const TRACKERS: [Tracker; 2] = [Tracker::Linear, Tracker::Jira];

const fn key_of(tracker: Tracker) -> &'static str {
    match tracker {
        Tracker::Linear => "linear",
        Tracker::Jira => "jira",
    }
}

impl Stored {
    /// Whether something is kept for the tracker, wherever its token is.
    pub fn has(&self, tracker: Tracker) -> bool {
        match tracker {
            Tracker::Linear => self.linear.is_some() || self.in_keyring(tracker),
            Tracker::Jira => self.jira.is_some(),
        }
    }

    fn in_keyring(&self, tracker: Tracker) -> bool {
        self.keyring.iter().any(|name| name == key_of(tracker))
    }

    /// The token of the tracker that the file itself holds.
    fn plain(&self, tracker: Tracker) -> Option<&str> {
        match tracker {
            Tracker::Linear => self.linear.as_deref(),
            Tracker::Jira => self
                .jira
                .as_ref()
                .map(|jira| jira.token.as_str())
                .filter(|token| !token.is_empty()),
        }
    }

    /// Leave the token out of the file, as one that the keyring has.
    fn put_away(&mut self, tracker: Tracker) {
        match tracker {
            Tracker::Linear => self.linear = None,
            Tracker::Jira => {
                if let Some(jira) = &mut self.jira {
                    jira.token.clear();
                }
            }
        }
        if !self.in_keyring(tracker) {
            self.keyring.push(key_of(tracker).to_owned());
        }
    }

    fn forget(&mut self, tracker: Tracker) {
        match tracker {
            Tracker::Linear => self.linear = None,
            Tracker::Jira => self.jira = None,
        }
        self.keyring.retain(|name| name != key_of(tracker));
    }
}

/// One thing at a time changes the file and the keyring, so that what is being moved is not brought back after it was
/// disconnected.
static CHANGING: Mutex<()> = Mutex::new(());

fn changing() -> MutexGuard<'static, ()> {
    CHANGING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Under what the token of a tracker is in the keyring: the file that names it, so that two data directories have
/// their own, and for Jira the site, so that a token is never given to another one.
fn attributes<'a>(
    file: &'a Path,
    tracker: Tracker,
    stored: &'a Stored,
) -> Vec<(&'static str, &'a OsStr)> {
    let mut found = vec![
        ("integrations", file.as_os_str()),
        ("tracker", OsStr::new(key_of(tracker))),
    ];
    if tracker == Tracker::Jira
        && let Some(jira) = &stored.jira
    {
        found.push(("site", OsStr::new(&jira.url)));
    }
    found
}

/// Put a token into the keyring, and see that it comes back as it went in.
fn keep(
    file: &Path,
    tools: &SecretTools,
    tracker: Tracker,
    stored: &Stored,
    token: &str,
) -> Result<(), String> {
    let label = match tracker {
        Tracker::Linear => "orcxide Linear API key",
        Tracker::Jira => "orcxide Jira API token",
    };
    let attributes = attributes(file, tracker, stored);
    tools.store_entry(label, &attributes, token)?;
    if tools.lookup_entry(&attributes)? == token {
        Ok(())
    } else {
        Err(tr("the keyring did not give back what it was given").to_owned())
    }
}

/// The file beside the registry of projects.
pub fn file_of_user() -> Option<PathBuf> {
    Some(
        Places::of_user()?
            .registry
            .with_file_name("integrations.json"),
    )
}

/// What the file says.
pub fn load(file: &Path) -> Stored {
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Write it so that only the user can read it; with nothing connected there is no file.
pub fn save(file: &Path, stored: &Stored) -> io::Result<()> {
    if *stored == Stored::default() {
        return match fs::remove_file(file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory)?;
    }
    let part = file.with_extension("part");
    let _ = fs::remove_file(&part);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)?
        .write_all(&serde_json::to_vec(stored)?)?;
    fs::rename(&part, file)
}

/// Move the tokens that the file holds into the keyring. One leaves the file only once the keyring has given it back;
/// the others stay where they are, and why is told.
pub fn move_to_keyring(file: &Path, tools: &SecretTools) -> Vec<(Tracker, String)> {
    let _alone = changing();
    let mut stored = load(file);
    let mut left = Vec::new();
    for tracker in TRACKERS {
        let Some(token) = stored.plain(tracker).map(str::to_owned) else {
            continue;
        };
        if let Err(problem) = keep(file, tools, tracker, &stored, &token) {
            left.push((tracker, problem));
            continue;
        }
        let mut moved = stored.clone();
        moved.put_away(tracker);
        match save(file, &moved) {
            Ok(()) => stored = moved,
            Err(error) => left.push((tracker, error.to_string())),
        }
    }
    left
}

/// The sign-ins with their tokens, as far as they can be had; and why one cannot.
#[derive(Clone, Default)]
pub struct Kept {
    pub tokens: Stored,
    pub unread: Vec<(Tracker, String)>,
}

/// What is kept of the `trackers`, with their tokens from the keyring.
pub fn open(file: &Path, tools: &SecretTools, trackers: &[Tracker]) -> Kept {
    let _alone = changing();
    let stored = load(file);
    let mut kept = Kept {
        tokens: stored.clone(),
        unread: Vec::new(),
    };
    for tracker in TRACKERS {
        if !trackers.contains(&tracker) {
            kept.tokens.forget(tracker);
            continue;
        }
        if stored.plain(tracker).is_some() || !stored.in_keyring(tracker) {
            continue;
        }
        match tools.lookup_entry(&attributes(file, tracker, &stored)) {
            Ok(token) => match tracker {
                Tracker::Linear => kept.tokens.linear = Some(token),
                Tracker::Jira => {
                    if let Some(jira) = &mut kept.tokens.jira {
                        jira.token = token;
                    }
                }
            },
            Err(problem) => {
                kept.tokens.forget(tracker);
                kept.unread.push((tracker, problem));
            }
        }
    }
    kept
}

/// A sign-in that was typed into the window.
pub enum SignIn {
    Linear(String),
    Jira(Jira),
}

impl SignIn {
    pub const fn tracker(&self) -> Tracker {
        match self {
            Self::Linear(_) => Tracker::Linear,
            Self::Jira(_) => Tracker::Jira,
        }
    }

    /// It alone, to ask the tracker with before it is kept.
    pub fn alone(&self) -> Stored {
        match self {
            Self::Linear(key) => Stored {
                linear: Some(key.clone()),
                ..Stored::default()
            },
            Self::Jira(jira) => Stored {
                jira: Some(jira.clone()),
                ..Stored::default()
            },
        }
    }
}

/// Keep a sign-in: its token in the keyring, the rest in the file. Without a keyring nothing is kept, and what was
/// there stays.
pub fn connect(file: &Path, tools: &SecretTools, sign_in: &SignIn) -> Result<(), String> {
    let _alone = changing();
    let tracker = sign_in.tracker();
    let before = load(file);
    let mut stored = before.clone();
    let token = match sign_in {
        SignIn::Linear(key) => key.clone(),
        SignIn::Jira(jira) => {
            stored.jira = Some(jira.clone());
            jira.token.clone()
        }
    };
    keep(file, tools, tracker, &stored, &token)?;
    stored.put_away(tracker);
    save(file, &stored).map_err(|error| error.to_string())?;
    // The token of a site that was left is of no use any more.
    let left = tracker == Tracker::Jira
        && before.in_keyring(tracker)
        && before.jira.as_ref().map(|jira| &jira.url) != stored.jira.as_ref().map(|jira| &jira.url);
    if left {
        tools.clear_entry(&attributes(file, tracker, &before))?;
    }
    Ok(())
}

/// Remove what is kept for a tracker. When the keyring cannot be asked to let go of its token, all of it stays.
pub fn disconnect(file: &Path, tools: &SecretTools, tracker: Tracker) -> Result<(), String> {
    let _alone = changing();
    let mut stored = load(file);
    if stored.in_keyring(tracker) {
        tools.clear_entry(&attributes(file, tracker, &stored))?;
    }
    stored.forget(tracker);
    save(file, &stored).map_err(|error| error.to_string())
}

/// The variables of the trackers: those of the environment, and what the window keeps for a tracker whose token the
/// environment does not give. A kept token never goes to an address of the environment.
pub fn layered(
    said: impl Fn(&str) -> Option<String>,
    stored: Stored,
) -> impl Fn(&str) -> Option<String> {
    move |name| {
        if name == "ORCXIDE_LINEAR_API_KEY" {
            return said(name).or_else(|| stored.linear.clone());
        }
        if name.starts_with("ORCXIDE_JIRA_")
            && said("ORCXIDE_JIRA_API_TOKEN").is_none()
            && let Some(jira) = &stored.jira
        {
            return match name {
                "ORCXIDE_JIRA_URL" => Some(jira.url.clone()),
                "ORCXIDE_JIRA_EMAIL" => Some(jira.email.clone()),
                "ORCXIDE_JIRA_AUTH_TYPE" => jira.server.then(|| "server".to_owned()),
                "ORCXIDE_JIRA_API_URL" => jira.gateway.clone(),
                "ORCXIDE_JIRA_API_TOKEN" => Some(jira.token.clone()),
                _ => None,
            };
        }
        said(name)
    }
}

/// Ask the tracker who the token belongs to, and give the name it answers.
pub fn verify(tracker: Tracker, env: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let service = trackers::configured(tracker, env)?;
    let answer = match tracker {
        Tracker::Linear => {
            trackers::graphql(&service, "query { viewer { name } }", &json!({}))?["viewer"].take()
        }
        Tracker::Jira => {
            let url = service.url("/rest/api/3/myself");
            trackers::ask(&service, "GET", &url, None)?
        }
    };
    ["displayName", "name"]
        .iter()
        .find_map(|key| answer[*key].as_str())
        .map(str::to_owned)
        .ok_or_else(|| tr("Connection failed").to_owned())
}

/// Whether a command line client can be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Client {
    Connected,
    NotInstalled,
    NotAuthenticated,
}

pub fn client(cli: &Gh) -> Client {
    match cli.run(&["auth", "status"], None) {
        Ok(_) => Client::Connected,
        Err(error) if error.contains("(os error 2)") => Client::NotInstalled,
        Err(_) => Client::NotAuthenticated,
    }
}

/// What is left of one budget; `reset` is in seconds since 1970.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bucket {
    pub name: &'static str,
    pub remaining: u64,
    pub limit: u64,
    pub reset: Option<u64>,
}

/// The budgets of GitHub. Asking costs nothing of them.
pub fn github_budget(gh: &Gh) -> Result<Vec<Bucket>, String> {
    let answer = gh.json(&["api", "rate_limit"])?;
    let bucket = |name: &'static str, key: &str| {
        let of: &Value = &answer["resources"][key];
        Some(Bucket {
            name,
            remaining: of["remaining"].as_u64()?,
            limit: of["limit"].as_u64()?,
            reset: of["reset"].as_u64(),
        })
    };
    let found: Vec<Bucket> = [
        ("REST", "core"),
        ("Search", "search"),
        ("GraphQL", "graphql"),
    ]
    .into_iter()
    .filter_map(|(name, key)| bucket(name, key))
    .collect();
    Ok(found)
}

/// The budget of GitLab, from the headers of an answer; nothing on a host that sends none.
pub fn gitlab_budget(glab: &Gh) -> Result<Vec<Bucket>, String> {
    let answer = glab.run(&["api", "-i", "user"], None)?;
    Ok(headers_budget(&String::from_utf8_lossy(&answer))
        .into_iter()
        .collect())
}

fn headers_budget(answer: &str) -> Option<Bucket> {
    let header = |name: &str| -> Option<u64> {
        answer
            .lines()
            .take_while(|line| !line.trim().is_empty())
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| {
                let key = key.trim().to_ascii_lowercase();
                key.strip_prefix("x-").unwrap_or(&key) == name
            })
            .and_then(|(_, value)| value.trim().parse().ok())
    };
    Some(Bucket {
        name: "REST",
        remaining: header("ratelimit-remaining")?,
        limit: header("ratelimit-limit")?,
        reset: header("ratelimit-reset"),
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::github::trackers::tests::{answering, env};

    /// A keyring of files beside the script. With a file `refused` it takes nothing, with `wrong` it gives back
    /// something else.
    const KEYRING: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$@" >> "$here/called"
verb=$1; shift
case $verb in store) shift ;; esac
key=$(printf '%s' "$*" | tr -c 'a-zA-Z0-9' _ | tail -c 60)
[ -e "$here/refused" ] && { echo "no keyring" >&2; exit 1; }
case $verb in
    store) cat > "$here/kept-$key" ;;
    lookup) [ -e "$here/wrong" ] && { printf else; exit 0; }
        cat "$here/kept-$key" 2>/dev/null || exit 1 ;;
    clear) rm -f "$here/kept-$key" ;;
esac
"#;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).expect("directory");
            crate::stand_in::write(root.join("secret-tool"), KEYRING);
            Self(root)
        }

        fn file(&self) -> PathBuf {
            self.0.join("integrations.json")
        }

        fn tools(&self) -> SecretTools {
            SecretTools {
                secret_tool: self.0.join("secret-tool"),
                ..SecretTools::default()
            }
        }

        fn written(&self) -> String {
            fs::read_to_string(self.file()).unwrap_or_default()
        }

        fn entries(&self) -> usize {
            let names = fs::read_dir(&self.0).expect("directory").flatten();
            names
                .filter(|e| e.file_name().to_string_lossy().starts_with("kept-"))
                .count()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn plain_tokens_are_moved_and_none_is_lost_without_a_keyring() {
        let scratch = Scratch::new("move-tokens");
        let (file, tools) = (scratch.file(), scratch.tools());
        save(&file, &stored()).expect("save");

        let none = SecretTools {
            secret_tool: "/nonexistent/secret-tool".into(),
            ..SecretTools::default()
        };
        assert_eq!(move_to_keyring(&file, &none).len(), 2);
        assert!(load(&file) == stored());
        for trouble in ["refused", "wrong"] {
            fs::write(scratch.0.join(trouble), "").expect("trouble");
            assert_eq!(move_to_keyring(&file, &tools).len(), 2, "{trouble}");
            assert!(load(&file) == stored(), "{trouble}");
            fs::remove_file(scratch.0.join(trouble)).expect("over");
        }
        // They work from the file meanwhile.
        assert!(open(&file, &none, &TRACKERS).tokens == stored());

        assert_eq!(move_to_keyring(&file, &tools), []);
        let written = scratch.written();
        assert!(!written.contains("lin_kept"), "{written}");
        assert!(!written.contains(r#""token""#), "{written}");
        assert!(written.contains("https://kept.example"), "{written}");
        let mode = fs::metadata(&file).expect("file").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let opened = open(&file, &tools, &TRACKERS);
        assert_eq!(opened.unread, []);
        assert_eq!(opened.tokens.linear.as_deref(), Some("lin_kept"));
        assert_eq!(opened.tokens.jira.expect("jira").token, "kept");
        let called = fs::read_to_string(scratch.0.join("called")).expect("calls");
        assert!(!called.contains("lin_kept"), "{called}");

        // One tracker alone is asked for.
        let one = open(&file, &tools, &[Tracker::Linear]).tokens;
        assert!(one.jira.is_none() && one.linear.is_some());
        // A keyring that cannot be asked gives nothing, and says why.
        let unread = open(&file, &none, &TRACKERS);
        assert!(unread.tokens.linear.is_none() && unread.tokens.jira.is_none());
        assert_eq!(unread.unread.len(), 2);
    }

    #[test]
    fn without_a_keyring_nothing_typed_is_kept_and_nothing_is_forgotten() {
        let scratch = Scratch::new("connect-tokens");
        let (file, tools) = (scratch.file(), scratch.tools());
        connect(&file, &tools, &SignIn::Linear("lin_one".to_owned())).expect("kept");
        let before = scratch.written();
        assert!(!before.contains("lin_one"), "{before}");

        fs::write(scratch.0.join("refused"), "").expect("trouble");
        let typed = SignIn::Linear("lin_two".to_owned());
        assert!(connect(&file, &tools, &typed).is_err());
        assert!(disconnect(&file, &tools, Tracker::Linear).is_err());
        assert_eq!(scratch.written(), before);
        fs::remove_file(scratch.0.join("refused")).expect("over");
        let kept = open(&file, &tools, &TRACKERS).tokens;
        assert_eq!(kept.linear.as_deref(), Some("lin_one"));

        disconnect(&file, &tools, Tracker::Linear).expect("gone");
        assert!(!file.exists());
        assert_eq!(scratch.entries(), 0);
    }

    #[test]
    fn a_token_of_jira_is_of_its_site_alone() {
        let scratch = Scratch::new("jira-sites");
        let (file, tools) = (scratch.file(), scratch.tools());
        let mut jira = stored().jira.expect("jira");
        connect(&file, &tools, &SignIn::Jira(jira.clone())).expect("kept");
        "https://other.example".clone_into(&mut jira.url);
        // A file that was made to name another site gets no token.
        let edited = scratch
            .written()
            .replace("kept.example\"", "other.example\"");
        let first = scratch.written();
        fs::write(&file, edited).expect("edited");
        assert!(open(&file, &tools, &TRACKERS).tokens.jira.is_none());
        fs::write(&file, first).expect("back");
        // Another site takes the place of the first, whose token goes.
        connect(&file, &tools, &SignIn::Jira(jira)).expect("kept");
        assert_eq!(scratch.entries(), 1);
    }

    fn stored() -> Stored {
        Stored {
            linear: Some("lin_kept".to_owned()),
            jira: Some(Jira {
                url: "https://kept.example".to_owned(),
                email: "a@kept.example".to_owned(),
                token: "kept".to_owned(),
                ..Jira::default()
            }),
            keyring: Vec::new(),
        }
    }

    #[test]
    fn what_is_kept_only_the_user_reads_and_nothing_leaves_no_file() {
        let file = std::env::temp_dir().join(format!("orcxide-kept-{}.json", std::process::id()));
        save(&file, &stored()).expect("save");
        let mode = fs::metadata(&file).expect("file").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(load(&file) == stored());
        save(&file, &Stored::default()).expect("save");
        assert!(!file.exists());
    }

    #[test]
    fn a_kept_token_never_goes_to_an_address_of_the_environment() {
        let said = env(&[("ORCXIDE_JIRA_URL", "https://else.example")]);
        let all = layered(said, stored());
        assert_eq!(
            all("ORCXIDE_JIRA_URL").as_deref(),
            Some("https://kept.example")
        );
        assert_eq!(all("ORCXIDE_JIRA_API_TOKEN").as_deref(), Some("kept"));
        assert_eq!(all("ORCXIDE_LINEAR_API_KEY").as_deref(), Some("lin_kept"));
        // A token of the environment takes nothing of what is kept.
        let said = env(&[("ORCXIDE_JIRA_API_TOKEN", "said")]);
        let all = layered(said, stored());
        assert_eq!(all("ORCXIDE_JIRA_API_TOKEN").as_deref(), Some("said"));
        assert_eq!(all("ORCXIDE_JIRA_URL"), None);
    }

    #[test]
    fn the_budget_of_gitlab_is_read_from_the_headers() {
        let answer = "HTTP/2.0 200 OK\r\nRatelimit-Limit: 2000\r\nRatelimit-Remaining: 1990\r\n\
                      Ratelimit-Reset: 100\r\n\r\n{\"ratelimit-limit\":1}";
        let bucket = headers_budget(answer).expect("bucket");
        assert_eq!(
            (bucket.remaining, bucket.limit, bucket.reset),
            (1990, 2000, Some(100))
        );
        assert_eq!(headers_budget("HTTP/2.0 200 OK\r\n\r\n{}"), None);
    }

    #[test]
    fn a_jira_server_is_verified_with_the_name_or_the_token_alone() {
        let (url, served) = answering(&[r#"{"name":"ann"}"#]);
        let jira = Jira {
            url,
            token: "pat".to_owned(),
            server: true,
            ..Jira::default()
        };
        assert!(verify_jira(jira.clone()).expect("verified") == jira);
        let asked = served.join().expect("served");
        assert!(
            asked[0].starts_with("GET /rest/api/2/myself "),
            "{}",
            asked[0]
        );
        assert!(asked[0].contains("Bearer pat"), "{}", asked[0]);
    }

    #[test]
    fn a_site_address_is_made_whole_and_atlassians_own_is_cloud() {
        assert_eq!(
            site_url(" jira.example.com/jira/?x=1 ").as_deref(),
            Some("https://jira.example.com/jira")
        );
        assert_eq!(site_url("ftp://jira.example.com"), None);
        assert_eq!(site_url("https://a:b@jira.example.com"), None);
        assert!(is_cloud_site("https://team.atlassian.net"));
        assert!(!is_cloud_site("https://jira.example.com"));
    }

    #[test]
    fn a_tracker_says_who_the_token_is_of() {
        let (url, _) = answering(&[r#"{"data":{"viewer":{"name":"Ann"}}}"#]);
        let pairs = [
            ("ORCXIDE_LINEAR_API_KEY", "k"),
            ("ORCXIDE_LINEAR_API_URL", url.as_str()),
        ];
        let env = env(&pairs);
        assert_eq!(verify(Tracker::Linear, &env), Ok("Ann".to_owned()));
    }
}
