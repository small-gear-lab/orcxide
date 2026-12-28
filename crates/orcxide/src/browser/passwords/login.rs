//! Whether a login that was typed worked, and what to offer to save of it. The signals are Chromium's, rebuilt from
//! events of the page and of navigation: kept when typed, failed on an HTTP error or when the same form shows up
//! again, succeeded when the next page settles without it or the form that was submitted goes away.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser-passwords/browser-password-login-tracker.ts`, `browser-password-save-decision.ts` and
//! `src/shared/browser/passwords/browser-password-same-form.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::origin::registrable;

/// A form that is still there this long after it was submitted means that the login failed.
const SAME_DOCUMENT_FAILURE: Duration = Duration::from_secs(6);
/// What the next document has to show the same form again.
const NEXT_DOCUMENT_SETTLE: Duration = Duration::from_millis(2500);
/// A username that was typed on a first step is kept this long.
const USERNAME_TTL: Duration = Duration::from_mins(5);
const MAX_USERNAMES: usize = 10;

/// What a page may say, which is no one's to trust: longer texts are refused.
const SHORT: usize = 2048;
const SECRET: usize = 1000;
pub const MAX_FORMS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FormKind {
    Login,
    Signup,
    Change,
    UsernameOnly,
}

/// One sign-in form as the page describes it, without values.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Form {
    /// The same for as long as the document holds the form.
    #[serde(rename = "formSignature")]
    pub signature: String,
    pub kind: FormKind,
    pub username_field_name: Option<String>,
    pub password_field_name: Option<String>,
    pub action: Option<String>,
}

impl Form {
    pub fn within_limits(&self) -> bool {
        self.signature.len() <= SHORT
            && [
                &self.username_field_name,
                &self.password_field_name,
                &self.action,
            ]
            .into_iter()
            .all(|text| text.as_ref().is_none_or(|text| text.len() <= SHORT))
    }
}

/// What the person typed into a form.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capture {
    #[serde(flatten)]
    pub form: Form,
    pub username: Option<String>,
    pub password: Option<String>,
    pub new_password: Option<String>,
}

// A password is never written where it could be read.
impl fmt::Debug for Capture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Capture")
            .field("form", &self.form)
            .finish_non_exhaustive()
    }
}

impl Capture {
    pub fn within_limits(&self) -> bool {
        self.form.within_limits()
            && [&self.username, &self.password, &self.new_password]
                .into_iter()
                .all(|text| text.as_ref().is_none_or(|text| text.len() <= SECRET))
    }

    /// The password that a login leaves in use.
    pub fn secret(&self) -> Option<&str> {
        let new = self.new_password.as_deref().filter(|p| !p.is_empty());
        new.or_else(|| self.password.as_deref().filter(|p| !p.is_empty()))
    }
}

fn same_kind(form: FormKind, submitted: FormKind) -> bool {
    if form == FormKind::UsernameOnly || submitted == FormKind::UsernameOnly {
        return form == submitted;
    }
    // A form of two passwords is a sign-up while they match and a change once they are cleared.
    (form == FormKind::Login) == (submitted == FormKind::Login)
}

/// Whether `form` is the form that was submitted, also after it was drawn or loaded again.
fn same_form(form: &Form, submitted: &Form) -> bool {
    let kind = same_kind(form.kind, submitted.kind);
    if kind && form.signature == submitted.signature {
        return true;
    }
    if form.action.as_deref().is_some_and(|a| !a.is_empty()) && form.action == submitted.action {
        // A password step that loads its username step again, apart from a sign-up and a login.
        return kind || form.kind == FormKind::UsernameOnly;
    }
    if !kind {
        return false;
    }
    if form.password_field_name.is_some()
        && form.password_field_name == submitted.password_field_name
        && form.username_field_name == submitted.username_field_name
    {
        return true;
    }
    submitted.action.is_none()
        && form.action.is_none()
        && submitted.password_field_name.is_none()
        && form.password_field_name.is_none()
        && form.username_field_name == submitted.username_field_name
        && form.kind != FormKind::UsernameOnly
}

/// A login that worked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Succeeded {
    pub origin: String,
    pub capture: Capture,
    /// The form's own, or one typed on an earlier step on the same site.
    pub username: Option<String>,
}

/// What the tracker decided.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Succeeded(Box<Succeeded>),
    /// A login that seemed to work shows its form again.
    Retracted,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Still on the same document.
    Submitted,
    /// Another document is being loaded.
    Navigating,
    /// The next document is read, and may show the form again.
    Loaded,
}

struct Attempt {
    origin: String,
    capture: Capture,
    /// The username of a first step, as it was when this attempt started.
    fallback: Option<String>,
    started: Instant,
    stage: Stage,
    /// When its stage ends by itself.
    until: Option<Instant>,
}

struct Username {
    site: String,
    name: String,
    at: Instant,
}

struct SameDocument {
    origin: String,
    signature: String,
    username: Option<String>,
}

/// The logins of one tab. Each call says the time, so that nothing here waits.
#[derive(Default)]
pub struct Tracker {
    pending: Option<(String, Capture)>,
    attempt: Option<Attempt>,
    last: Option<SameDocument>,
    usernames: Vec<Username>,
}

impl Tracker {
    pub fn typed(&mut self, origin: &str, capture: Capture) {
        if capture.secret().is_some() {
            self.pending = Some((origin.to_owned(), capture));
        } else if self.pending.as_ref().is_some_and(|(of, pending)| {
            of == origin && pending.form.signature == capture.form.signature
        }) {
            self.pending = None;
        }
    }

    pub fn submitted(&mut self, origin: &str, capture: Capture, now: Instant) {
        if capture.secret().is_none() {
            if let Some(name) = capture.username.filter(|name| !name.is_empty()) {
                self.remember(origin, name, now);
            }
            return;
        }
        self.start(origin.to_owned(), capture, Stage::Submitted, now);
    }

    /// `by_page` is whether the page itself navigates: a link, a form or a script.
    pub fn navigation_started(&mut self, by_page: bool, now: Instant) {
        self.last = None;
        if let Some(attempt) = &mut self.attempt
            && (attempt.stage == Stage::Submitted || by_page)
        {
            attempt.stage = Stage::Navigating;
            attempt.until = None;
            return;
        }
        // A form or a script that navigates without a submit that was seen still counts.
        if by_page && let Some((origin, capture)) = self.pending.take() {
            self.start(origin, capture, Stage::Navigating, now);
            return;
        }
        self.drop_attempt();
    }

    pub fn navigated(&mut self, status: u64) {
        if status >= 400 && self.stage() == Some(Stage::Navigating) {
            self.drop_attempt();
        }
    }

    pub fn document_ready(&mut self, now: Instant) {
        if let Some(attempt) = &mut self.attempt
            && attempt.stage == Stage::Navigating
        {
            attempt.stage = Stage::Loaded;
            attempt.until = Some(now + NEXT_DOCUMENT_SETTLE);
        }
    }

    /// The forms of a page matter only while a login that navigated there waits to settle.
    pub fn wants_forms(&self) -> bool {
        self.stage() == Some(Stage::Loaded)
    }

    pub fn page_forms(&mut self, forms: &[Form]) {
        let again = self.attempt.as_ref().is_some_and(|attempt| {
            attempt.stage == Stage::Loaded
                && forms
                    .iter()
                    .any(|form| same_form(form, &attempt.capture.form))
        });
        if again {
            self.drop_attempt();
        }
    }

    pub fn form_gone(&mut self, signature: &str, now: Instant) -> Option<Outcome> {
        let gone = self.attempt.as_ref().is_some_and(|attempt| {
            attempt.stage != Stage::Navigating && attempt.capture.form.signature == signature
        });
        gone.then(|| self.succeed(now)).flatten()
    }

    pub fn form_returned(&mut self, signature: &str, now: Instant) -> Option<Outcome> {
        if self.attempt.as_ref().is_some_and(|attempt| {
            attempt.stage == Stage::Submitted && attempt.capture.form.signature == signature
        }) {
            let attempt = self.attempt.take()?;
            self.keep_username(&attempt.origin, attempt.capture.username, now);
            self.pending = None;
            return None;
        }
        let retracted = self.last.take_if(|last| last.signature == signature)?;
        self.keep_username(&retracted.origin, retracted.username, now);
        Some(Outcome::Retracted)
    }

    pub fn navigation_failed(&mut self) {
        self.drop_attempt();
    }

    /// What the passing of time decides.
    pub fn tick(&mut self, now: Instant) -> Option<Outcome> {
        let attempt = self.attempt.as_ref()?;
        if attempt.until.is_none_or(|until| now < until) {
            return None;
        }
        if attempt.stage == Stage::Loaded {
            return self.succeed(now);
        }
        self.drop_attempt();
        None
    }

    fn stage(&self) -> Option<Stage> {
        self.attempt.as_ref().map(|attempt| attempt.stage)
    }

    fn drop_attempt(&mut self) {
        self.pending = None;
        self.attempt = None;
    }

    fn start(&mut self, origin: String, capture: Capture, stage: Stage, now: Instant) {
        self.pending = None;
        self.last = None;
        let named = capture.username.as_ref().is_some_and(|n| !n.is_empty());
        if named {
            self.forget_username(&origin, now);
        }
        let fallback = if named {
            None
        } else {
            self.username(&origin, now)
        };
        let until = (stage == Stage::Submitted).then(|| now + SAME_DOCUMENT_FAILURE);
        self.attempt = Some(Attempt {
            origin,
            capture,
            fallback,
            started: now,
            stage,
            until,
        });
    }

    fn succeed(&mut self, now: Instant) -> Option<Outcome> {
        let attempt = self.attempt.take()?;
        self.pending = None;
        let username = attempt
            .capture
            .username
            .clone()
            .filter(|name| !name.is_empty())
            .or_else(|| attempt.fallback.clone());
        // What was remembered up to this attempt goes, without a newer first step of another.
        self.forget_username(&attempt.origin, attempt.started.min(now));
        self.last = (attempt.stage == Stage::Submitted).then(|| SameDocument {
            origin: attempt.origin.clone(),
            signature: attempt.capture.form.signature.clone(),
            username: username.clone(),
        });
        Some(Outcome::Succeeded(Box::new(Succeeded {
            origin: attempt.origin,
            capture: attempt.capture,
            username,
        })))
    }

    fn keep_username(&mut self, origin: &str, name: Option<String>, now: Instant) {
        if let Some(name) = name.filter(|name| !name.is_empty())
            && self.username(origin, now).is_none()
        {
            self.remember(origin, name, now);
        }
    }

    fn remember(&mut self, origin: &str, name: String, now: Instant) {
        let Some(site) = registrable(origin) else {
            return;
        };
        self.usernames.retain(|held| held.site != site);
        self.usernames.insert(
            0,
            Username {
                site,
                name,
                at: now,
            },
        );
        self.usernames.truncate(MAX_USERNAMES);
    }

    fn username(&self, origin: &str, now: Instant) -> Option<String> {
        let site = registrable(origin)?;
        self.usernames
            .iter()
            .find(|held| held.site == site && now.duration_since(held.at) <= USERNAME_TTL)
            .map(|held| held.name.clone())
    }

    fn forget_username(&mut self, origin: &str, up_to: Instant) {
        if let Some(site) = registrable(origin) {
            self.usernames
                .retain(|held| held.site != site || held.at > up_to);
        }
    }
}

/// One login that is saved for the exact origin, for the comparison.
pub struct Saved {
    pub id: String,
    pub username: String,
    pub password: String,
}

#[derive(PartialEq, Eq)]
pub enum Decision {
    /// Nothing to offer; the login that was used, if it is saved.
    Nothing(Option<String>),
    Save(String),
    Update {
        id: String,
        username: String,
    },
}

/// Chrome's table of saving and updating for a login that worked.
pub fn decide(username: Option<&str>, password: &str, kind: FormKind, saved: &[Saved]) -> Decision {
    let username = username.unwrap_or_default().trim();
    if !username.is_empty() {
        return match saved.iter().find(|login| login.username == username) {
            None => Decision::Save(username.to_owned()),
            Some(login) if login.password == password => Decision::Nothing(Some(login.id.clone())),
            Some(login) => Decision::Update {
                id: login.id.clone(),
                username: username.to_owned(),
            },
        };
    }
    // Without a field of a username, as to change a password, the password tells.
    if let Some(login) = saved.iter().find(|login| login.password == password) {
        return Decision::Nothing(Some(login.id.clone()));
    }
    match saved {
        [only] if kind == FormKind::Change => Decision::Update {
            id: only.id.clone(),
            username: only.username.clone(),
        },
        _ => Decision::Save(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: &str = "https://example.com";

    fn capture(signature: &str, username: Option<&str>, password: Option<&str>) -> Capture {
        Capture {
            form: Form {
                signature: signature.to_owned(),
                kind: if password.is_some() {
                    FormKind::Login
                } else {
                    FormKind::UsernameOnly
                },
                username_field_name: Some("user".to_owned()),
                password_field_name: password.map(|_| "pass".to_owned()),
                action: Some("https://example.com/in".to_owned()),
            },
            username: username.map(str::to_owned),
            password: password.map(str::to_owned),
            new_password: None,
        }
    }

    fn name(outcome: Option<Outcome>) -> Option<String> {
        match outcome {
            Some(Outcome::Succeeded(login)) => login.username,
            _ => None,
        }
    }

    #[test]
    fn a_login_that_loads_another_page_succeeds_once_that_has_settled_without_the_form() {
        let at = Instant::now();
        let later = |ms| at + Duration::from_millis(ms);
        let mut tracker = Tracker::default();
        tracker.submitted(ORIGIN, capture("f", Some("marta"), Some("made-up")), at);
        tracker.navigation_started(true, at);
        tracker.navigated(200);
        tracker.document_ready(later(100));
        assert!(tracker.wants_forms());
        assert!(tracker.tick(later(2000)).is_none());
        assert_eq!(name(tracker.tick(later(2700))).as_deref(), Some("marta"));
        // The same form on the next page, or an error of the server, is a failure.
        for status in [200, 401] {
            tracker.submitted(ORIGIN, capture("f", Some("marta"), Some("wrong")), at);
            tracker.navigation_started(true, at);
            tracker.navigated(status);
            tracker.document_ready(at);
            tracker.page_forms(&[capture("g", None, Some("")).form]);
            assert!(tracker.tick(later(10_000)).is_none(), "{status}");
        }
    }

    #[test]
    fn a_form_that_stays_fails_and_one_that_goes_succeeds_until_it_returns() {
        let at = Instant::now();
        let mut tracker = Tracker::default();
        tracker.submitted(ORIGIN, capture("f", Some("a"), Some("x")), at);
        assert!(tracker.tick(at + Duration::from_secs(7)).is_none());
        assert!(
            tracker
                .form_gone("f", at + Duration::from_secs(8))
                .is_none()
        );
        tracker.submitted(ORIGIN, capture("f", Some("a"), Some("x")), at);
        assert_eq!(name(tracker.form_gone("f", at)).as_deref(), Some("a"));
        assert_eq!(tracker.form_returned("f", at), Some(Outcome::Retracted));
        assert_eq!(tracker.form_returned("f", at), None);
    }

    #[test]
    fn the_username_of_a_first_step_is_taken_on_the_same_site_for_five_minutes() {
        let at = Instant::now();
        let mut tracker = Tracker::default();
        let login = |tracker: &mut Tracker, origin: &str, at| {
            tracker.submitted(origin, capture("p", None, Some("x")), at);
            name(tracker.form_gone("p", at))
        };
        tracker.submitted(ORIGIN, capture("u", Some("marta"), None), at);
        assert_eq!(login(&mut tracker, "https://other.test", at), None);
        assert_eq!(
            login(&mut tracker, "https://id.example.com", at).as_deref(),
            Some("marta")
        );
        tracker.submitted(ORIGIN, capture("u", Some("marta"), None), at);
        let late = at + Duration::from_secs(301);
        assert_eq!(login(&mut tracker, ORIGIN, late), None);
    }

    #[test]
    fn typing_then_a_navigation_of_the_page_counts_and_one_of_the_person_does_not() {
        let at = Instant::now();
        let settle = at + Duration::from_secs(3);
        for (by_page, succeeds) in [(true, true), (false, false)] {
            let mut tracker = Tracker::default();
            tracker.typed(ORIGIN, capture("f", Some("a"), Some("x")));
            tracker.navigation_started(by_page, at);
            tracker.document_ready(at);
            assert_eq!(tracker.tick(settle).is_some(), succeeds);
        }
    }

    #[test]
    fn what_is_offered_follows_what_is_saved() {
        let saved = |id: &str, username: &str, password: &str| Saved {
            id: id.to_owned(),
            username: username.to_owned(),
            password: password.to_owned(),
        };
        let held = [saved("1", "a", "x")];
        let of = |user, password, kind| decide(user, password, kind, &held);
        assert!(of(Some(" a "), "x", FormKind::Login) == Decision::Nothing(Some("1".to_owned())));
        assert!(matches!(
            of(Some("a"), "y", FormKind::Login),
            Decision::Update { .. }
        ));
        assert!(of(Some("b"), "x", FormKind::Login) == Decision::Save("b".to_owned()));
        assert!(of(None, "x", FormKind::Login) == Decision::Nothing(Some("1".to_owned())));
        assert!(matches!(
            of(None, "y", FormKind::Change),
            Decision::Update { .. }
        ));
        assert!(of(None, "y", FormKind::Login) == Decision::Save(String::new()));
        assert!(!format!("{:?}", capture("f", None, Some("secret"))).contains("secret"));
    }
}
