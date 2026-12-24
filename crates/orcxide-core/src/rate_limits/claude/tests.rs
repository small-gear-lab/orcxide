use std::fs;
use std::path::{Path, PathBuf};

use super::*;

/// A folder of an account, and a stand-in for `curl` that keeps what it is told and answers `answer`.
struct Stand(PathBuf);

impl Stand {
    fn new(name: &str, credentials: Option<&str>, answer: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("orcxide-claude-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        if let Some(credentials) = credentials {
            fs::write(root.join(".credentials.json"), credentials).expect("write");
        }
        fs::write(root.join("answer"), answer).expect("write");
        let script = format!(
            "cat > '{0}/told'; printf '%s\\n' \"$@\" > '{0}/arguments'; cat '{0}/answer'",
            root.display()
        );
        fs::write(root.join("curl.sh"), script).expect("write");
        Self(root)
    }

    fn ask(&self, now: u64) -> Reading {
        let script = self.0.join("curl.sh").display().to_string();
        let managed = self.0.join("managed.json").display().to_string();
        let env = |name: &str| (name == "ORCXIDE_CLAUDE_MANAGED_SETTINGS").then(|| managed.clone());
        read(
            &Ask {
                directory: &self.0,
                curl: &["sh", &script],
                env: &env,
                refusals: 0,
            },
            now,
        )
    }

    fn kept(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap_or_default()
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Stand {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const LOGIN: &str = r#"{"claudeAiOauth":{"accessToken":"stand-in","refreshToken":"stand-in-refresh","subscriptionType":"max"}}"#;

/// An invented answer in the shape of the endpoint's.
const ANSWER: &str = r#"{"five_hour":{"utilization":42.0,"resets_at":"2026-01-02T05:00:00Z"},"seven_day":{"utilization":7,"resets_at":1767700000},"limits":[{"kind":"weekly_scoped","percent":12,"resets_at":1767700000,"scope":{"model":{"display_name":"Fable"}}}],"spend":{"used":{"amount_minor":250,"currency":"EUR","exponent":2},"limit":{"amount_minor":1000,"currency":"EUR","exponent":2},"enabled":true}}
200 "#;

#[test]
fn the_token_goes_to_anthropic_on_the_input_of_curl() {
    let stand = Stand::new("asked", Some(LOGIN), ANSWER);
    let found = stand.ask(1000);
    assert!(
        stand
            .kept("told")
            .starts_with("url = \"https://api.anthropic.com/api/oauth/usage\"\n")
    );
    assert!(
        stand
            .kept("told")
            .contains("Authorization: Bearer stand-in\"")
    );
    assert!(!stand.kept("arguments").contains("stand-in"));
    assert!(!stand.kept("told").contains("proxy"));
    assert_eq!(
        (found.status, found.plan.as_deref()),
        (Status::Ok, Some("max"))
    );
    let session = found.session.expect("session");
    assert_eq!(session.resets, Some(1_767_330_000));
    assert!((session.used_percent - 42.0).abs() < f64::EPSILON);
    assert_eq!(found.weekly.map(|w| w.minutes), Some(10080));
    assert!(
        found
            .fable
            .is_some_and(|f| (f.used_percent - 12.0).abs() < f64::EPSILON)
    );
    assert_eq!(found.monthly, None);
    let extra = found.extra.expect("extra");
    assert_eq!(extra.currency.as_deref(), Some("EUR"));
    assert_eq!((extra.spent, extra.limit), (Some(2.5), Some(10.0)));
    assert_eq!(extra.spent_percent, Some(25.0));
}

#[test]
fn a_proxy_of_the_settings_of_claude_is_used() {
    let stand = Stand::new("proxy", Some(LOGIN), ANSWER);
    fs::write(
        stand.path().join("settings.json"),
        r#"{"env":{"HTTPS_PROXY":"http://proxy.invalid:3128","NO_PROXY":"a.invalid"}}"#,
    )
    .expect("write");
    stand.ask(1000);
    let told = stand.kept("told");
    assert!(told.contains("proxy = \"http://proxy.invalid:3128\"\n"));
    assert!(told.contains("noproxy = \"a.invalid\"\n"));
}

#[test]
fn refusals_say_what_is_to_be_done() {
    let stand = Stand::new("refused", Some(LOGIN), "{}\n401 ");
    assert_eq!(stand.ask(1000).failure, Some(Failure::StaleToken));
    let stand = Stand::new(
        "revoked",
        Some(LOGIN),
        "{\"error\":{\"message\":\"token revoked\"}}\n401 ",
    );
    assert_eq!(stand.ask(1000).error.as_deref(), Some(SIGN_IN));
    let stand = Stand::new("limited", Some(LOGIN), "{}\n429 600");
    let limited = stand.ask(1000);
    assert_eq!(
        (limited.failure, limited.retry_at),
        (Some(Failure::RateLimited), Some(1600))
    );
    let stand = Stand::new("broken", Some(LOGIN), "no\n200 ");
    assert_eq!(stand.ask(1000).failure, Some(Failure::Parse));
}

#[test]
fn without_a_login_nothing_is_asked() {
    let stand = Stand::new("absent", None, ANSWER);
    let found = stand.ask(1000);
    assert_eq!(
        (found.status, found.error.as_deref()),
        (Status::Unavailable, Some(NO_PLAN))
    );
    assert_eq!(stand.kept("told"), "");
    let stand = Stand::new(
        "cleared",
        Some(r#"{"claudeAiOauth":{"subscriptionType":"pro"}}"#),
        ANSWER,
    );
    assert_eq!(stand.ask(1000).failure, Some(Failure::MissingCredentials));
    assert_eq!(stand.kept("told"), "");
}

#[test]
fn a_seat_without_windows_shows_what_it_spends() {
    let data = serde_json::json!({"spend": {"used": {"amount_minor": 150, "exponent": 2},
        "limit": null, "cap": null, "balance": null, "enabled": true}});
    let found = reading(&data, Some("enterprise".to_owned()), 0);
    assert_eq!(found.extra.as_ref().and_then(|e| e.spent), Some(1.5));
    assert!(found.has_data());
    let data = serde_json::json!({"extra_usage": {"is_enabled": true, "monthly_limit": 2000,
        "used_credits": 500, "decimal_places": 2}});
    let found = reading(&data, None, 0);
    assert!(
        found
            .monthly
            .is_some_and(|m| (m.used_percent - 25.0).abs() < f64::EPSILON)
    );
}
