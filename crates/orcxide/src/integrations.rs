//! The services of Settings: whether each is connected, the sign-ins of Linear and Jira that the window keeps, and
//! what is left of the API budgets of GitHub and GitLab.
//!
//! The states, the words and the budgets follow Orca (<https://github.com/stablyai/orca>, commit 482c3f7633df):
//! src/renderer/src/components/integrations/, src/main/github/api/rate-limit.ts and
//! src/main/gitlab/requests/gitlab-auth-and-rate-limit.ts.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use orcxide_core::Places;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::github::Gh;
use crate::github::trackers::{self, Tracker};
use crate::i18n::tr;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jira {
    pub url: String,
    pub email: String,
    pub token: String,
}

/// What was typed into the window to connect the trackers. It is not `Debug`, so that it is never written to a log.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linear: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jira: Option<Jira>,
}

/// The file beside the registry of projects.
pub fn file_of_user() -> Option<PathBuf> {
    Some(
        Places::of_user()?
            .registry
            .with_file_name("integrations.json"),
    )
}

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
            let url = format!("{}/rest/api/3/myself", service.base);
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

    fn stored() -> Stored {
        Stored {
            linear: Some("lin_kept".to_owned()),
            jira: Some(Jira {
                url: "https://kept.example".to_owned(),
                email: "a@kept.example".to_owned(),
                token: "kept".to_owned(),
            }),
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
