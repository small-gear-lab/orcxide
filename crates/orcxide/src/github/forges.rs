//! The open reviews of repositories on Bitbucket, Gitea and Azure DevOps. These have no client to borrow the sign-in
//! from, so a token is read from the environment and kept nowhere. `curl` asks, and is given the token on its
//! standard input, so that it is not seen among the arguments of processes.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit 825c89df): src/main/bitbucket/ (client.ts,
//! bitbucket-auth-config.ts, repository-ref.ts), src/main/gitea/ (client.ts, auth-config.ts, repository-ref.ts) and
//! src/main/azure-devops/ (client.ts, azure-devops-api-request.ts, repository-ref.ts).
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use crate::i18n::tr;
use std::fmt::Write as _;
use std::io::Write as _;
use std::process::{Command, Stdio};

use serde_json::Value;

use super::items::{Checks, Item, Kind};

/// Reads a variable of the environment.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// What to ask, and with which `Authorization`.
#[derive(Debug, PartialEq, Eq)]
struct Question {
    url: String,
    authorization: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Forge {
    Bitbucket,
    Gitea,
    Azure,
}

/// The host of an address of a remote, and the path under it. Both forms of git are read.
pub fn parts(address: &str) -> Option<(String, Vec<&str>)> {
    let (authority, path) = match address.split_once("://") {
        Some(("http" | "https" | "ssh" | "git+ssh", rest)) => rest.split_once('/')?,
        Some(_) => return None,
        // `user@host:owner/name`
        None => address.split_once(':').filter(|(h, _)| !h.contains('/'))?,
    };
    let host = authority.rsplit('@').next()?.to_ascii_lowercase();
    let host = host.split(':').next()?.to_owned();
    let path = path.trim_end_matches('/').trim_end_matches(".git");
    let path: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    (!host.is_empty() && !path.is_empty()).then_some((host, path))
}

/// The host of an address of the web, without the port.
pub(super) fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split('/').next()?.rsplit('@').next()?;
    Some(authority.split(':').next()?.to_ascii_lowercase())
}

/// `user:secret` as the `Basic` authorization of HTTP has it.
pub(super) fn basic(user: &str, secret: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut said = String::from("Basic ");
    for chunk in format!("{user}:{secret}").as_bytes().chunks(3) {
        let byte = |at| u32::from(chunk.get(at).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for at in 0..4 {
            if at <= chunk.len() {
                said.push(char::from(ALPHABET[(bits >> (18 - 6 * at) & 63) as usize]));
            } else {
                said.push('=');
            }
        }
    }
    said
}

/// Where the API of a repository is, and with which `Authorization` it is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Api {
    /// The address of the repository in the API, without a slash at its end.
    pub base: String,
    pub authorization: String,
}

fn bitbucket(path: &[&str], env: Env) -> Result<Api, String> {
    let [.., workspace, name] = path else {
        return Err(tr("the address of origin names no repository").to_owned());
    };
    let authorization = if let Some(token) = env("ORCXIDE_BITBUCKET_ACCESS_TOKEN") {
        format!("Bearer {token}")
    } else {
        let email = env("ORCXIDE_BITBUCKET_EMAIL");
        let token = env("ORCXIDE_BITBUCKET_API_TOKEN");
        let (Some(email), Some(token)) = (email, token) else {
            return Err("Bitbucket: set ORCXIDE_BITBUCKET_ACCESS_TOKEN, or \
                ORCXIDE_BITBUCKET_EMAIL and ORCXIDE_BITBUCKET_API_TOKEN"
                .to_owned());
        };
        basic(&email, &token)
    };
    let api = env("ORCXIDE_BITBUCKET_API_URL")
        .unwrap_or_else(|| "https://api.bitbucket.org/2.0".to_owned());
    Ok(Api {
        base: format!(
            "{}/repositories/{workspace}/{name}",
            api.trim_end_matches('/')
        ),
        authorization,
    })
}

fn gitea(path: &[&str], env: Env) -> Result<Api, String> {
    let [.., owner, name] = path else {
        return Err(tr("the address of origin names no repository").to_owned());
    };
    let base = env("ORCXIDE_GITEA_URL").unwrap_or_default();
    let base = base.trim_end_matches('/').trim_end_matches("/api/v1");
    let token =
        env("ORCXIDE_GITEA_TOKEN").ok_or_else(|| "Gitea: set ORCXIDE_GITEA_TOKEN".to_owned())?;
    Ok(Api {
        base: format!("{base}/api/v1/repos/{owner}/{name}"),
        authorization: format!("token {token}"),
    })
}

/// The organization, project and repository of an Azure DevOps address, as the base of its API and the repository.
fn azure_repository(host: &str, path: &[&str], env: Env) -> Option<(String, String)> {
    if host == "ssh.dev.azure.com" || host == "vs-ssh.visualstudio.com" {
        let ["v3", organization, project, name] = path else {
            return None;
        };
        return Some((
            format!("https://dev.azure.com/{organization}/{project}"),
            (*name).to_owned(),
        ));
    }
    let at = path.iter().position(|p| p.eq_ignore_ascii_case("_git"))?;
    let name = path.get(at + 1)?;
    // With no project before `_git`, the project has the name of the repository.
    let mut before = path[..at].to_vec();
    let short = if host == "dev.azure.com" {
        before.len() == 1
    } else {
        before.is_empty()
    };
    if short {
        before.push(name);
    }
    let origin = match env("ORCXIDE_AZURE_DEVOPS_URL") {
        Some(url) if host_of(&url).as_deref() == Some(host) => {
            let scheme = url.split_once("://")?.0;
            let authority = url.split_once("://")?.1.split('/').next()?;
            format!("{scheme}://{authority}")
        }
        _ => format!("https://{host}"),
    };
    Some((format!("{origin}/{}", before.join("/")), (*name).to_owned()))
}

fn azure(host: &str, path: &[&str], env: Env) -> Result<Api, String> {
    let (base, name) = azure_repository(host, path, env)
        .ok_or_else(|| tr("the address of origin names no repository").to_owned())?;
    let authorization = if let Some(token) = env("ORCXIDE_AZURE_DEVOPS_ACCESS_TOKEN") {
        format!("Bearer {token}")
    } else {
        let token = env("ORCXIDE_AZURE_DEVOPS_TOKEN")
            .ok_or_else(|| "Azure DevOps: set ORCXIDE_AZURE_DEVOPS_TOKEN".to_owned())?;
        basic("", &token)
    };
    Ok(Api {
        base: format!("{base}/_apis/git/repositories/{name}"),
        authorization,
    })
}

/// Which forge the `origin` at this address is on, and where its API is. A token is only given to the host it is of:
/// the official one, or the one whose address the environment names.
pub(super) fn api_of(address: &str, env: Env) -> Option<(Forge, Result<Api, String>)> {
    let (host, path) = parts(address)?;
    let named = |variable| env(variable).and_then(|url| host_of(&url)) == Some(host.clone());
    if host == "bitbucket.org" || host == "altssh.bitbucket.org" {
        return Some((Forge::Bitbucket, bitbucket(&path, env)));
    }
    let of_azure = host == "dev.azure.com"
        || host == "ssh.dev.azure.com"
        || host.ends_with(".visualstudio.com")
        || named("ORCXIDE_AZURE_DEVOPS_URL");
    if of_azure {
        return Some((Forge::Azure, azure(&host, &path, env)));
    }
    named("ORCXIDE_GITEA_URL").then(|| (Forge::Gitea, gitea(&path, env)))
}

/// What is asked for the open reviews of a repository.
fn question(address: &str, env: Env) -> Option<(Forge, Result<Question, String>)> {
    let (forge, api) = api_of(address, env)?;
    let asked = match forge {
        Forge::Bitbucket => "pullrequests?state=OPEN&pagelen=50",
        Forge::Gitea => "pulls?state=open&limit=50",
        Forge::Azure => "pullRequests?searchCriteria.status=active&$top=50&api-version=7.1",
    };
    let question = api.map(|api| Question {
        url: format!("{}/{asked}", api.base),
        authorization: api.authorization,
    });
    Some((forge, question))
}

/// `value` inside quotes of a configuration of `curl`.
pub(super) fn quoted(value: &str) -> Result<String, String> {
    if value.chars().any(char::is_control) {
        return Err(tr("a token or an address has a control character").to_owned());
    }
    Ok(value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Why a request got no answer that could be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// What HTTP said, when the server answered.
    pub status: Option<u16>,
    /// Whether the server may have done what was asked all the same.
    pub unconfirmed: bool,
    pub message: String,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            status: None,
            unconfirmed: false,
            message,
        }
    }
}

/// What was answered, as text. `body` is sent with `POST` as JSON. Redirects are not followed, so the token stays
/// with the host it is for, and what is sent goes to `curl` on its standard input with the token.
pub(super) fn call(url: &str, authorization: &str, body: Option<&str>) -> Result<Value, Failure> {
    let mut config = format!(
        "url = \"{}\"\nheader = \"Authorization: {}\"\nheader = \"Accept: application/json\"\n",
        quoted(url)?,
        quoted(authorization)?
    );
    if let Some(body) = body {
        // JSON holds no control character, so it is one line of the configuration.
        let _ = write!(
            config,
            "header = \"Content-Type: application/json\"\ndata-binary = \"{}\"\n",
            quoted(body)?
        );
    }
    let failed = |error: std::io::Error| Failure::from(format!("curl: {error}"));
    let mut curl = Command::new("curl")
        .args(["-q", "--silent", "--show-error", "--globoff"])
        .args(["--write-out", "\n%{http_code}"])
        .args([
            "--max-time",
            if body.is_some() { "60" } else { "20" },
            "--proto",
            "=http,https",
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    if let Some(mut input) = curl.stdin.take() {
        input.write_all(config.as_bytes()).map_err(failed)?;
    }
    let output = curl.wait_with_output().map_err(failed)?;
    if !output.status.success() {
        return Err(Failure {
            status: None,
            // 28: it took too long, so the server may still be at it.
            unconfirmed: output.status.code() == Some(28),
            message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    let said = String::from_utf8_lossy(&output.stdout);
    let (said, status) = said.rsplit_once('\n').unwrap_or_default();
    let status: u16 = status.trim().parse().unwrap_or_default();
    let answer: Option<Value> = serde_json::from_str(said).ok();
    if !(200..300).contains(&status) {
        let told = answer.as_ref().and_then(|answer| {
            let told = answer["message"]
                .as_str()
                .or_else(|| answer["error"]["message"].as_str());
            told.map(str::to_owned)
        });
        return Err(Failure {
            status: Some(status),
            unconfirmed: false,
            message: format!("HTTP {status} {}", told.unwrap_or_default())
                .trim()
                .to_owned(),
        });
    }
    answer.ok_or_else(|| Failure::from(tr("the answer is not JSON").to_owned()))
}

fn ask(question: &Question) -> Result<Value, String> {
    call(&question.url, &question.authorization, None).map_err(|failure| failure.message)
}

fn read(forge: Forge, question: &Question, answer: &Value) -> Vec<Item> {
    let list = match forge {
        Forge::Bitbucket => &answer["values"],
        Forge::Gitea => answer,
        Forge::Azure => &answer["value"],
    };
    let items = list.as_array().into_iter().flatten();
    items
        .filter_map(|item| {
            let (number, url) = match forge {
                Forge::Bitbucket => (
                    item["id"].as_u64()?,
                    item["links"]["html"]["href"].as_str()?.to_owned(),
                ),
                Forge::Gitea => (
                    item["number"].as_u64()?,
                    item["html_url"].as_str()?.to_owned(),
                ),
                Forge::Azure => {
                    let number = item["pullRequestId"].as_u64()?;
                    let web = item["_links"]["web"]["href"].as_str();
                    let url = web.map(str::to_owned).or_else(|| {
                        let (base, rest) = question.url.split_once("/_apis/git/repositories/")?;
                        let name = rest.split('/').next()?;
                        Some(format!("{base}/_git/{name}/pullrequest/{number}"))
                    })?;
                    (number, url)
                }
            };
            // It is opened with the program the desktop has for the address.
            if !url.starts_with("https://") && !url.starts_with("http://") {
                return None;
            }
            Some(Item {
                number,
                title: item["title"].as_str()?.to_owned(),
                url,
                kind: Kind::Review,
                checks: Checks::None,
                done: "",
                about: super::items::About::default(),
            })
        })
        .collect()
}

/// The open reviews of the repository whose `origin` is at `address`; nothing when it is on none of these forges.
pub fn list(address: &str, env: Env) -> Option<Result<Vec<Item>, String>> {
    let (forge, question) = question(address, env)?;
    Some(question.and_then(|question| Ok(read(forge, &question, &ask(&question)?))))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use super::{Forge, basic, list, question};

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        let all: HashMap<_, _> = pairs.iter().copied().collect();
        move |name| all.get(name).map(|&v| v.to_owned())
    }

    fn asked(address: &str, pairs: &[(&str, &str)]) -> Option<(Forge, String, String)> {
        let (forge, question) = question(address, &env(pairs))?;
        let question = question.expect("a question");
        Some((forge, question.url, question.authorization))
    }

    #[test]
    fn a_token_goes_only_to_the_host_it_is_of() {
        assert_eq!(
            basic("Aladdin", "open sesame"),
            "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(basic("", "pat"), "Basic OnBhdA==");
        let all = [
            ("ORCXIDE_BITBUCKET_ACCESS_TOKEN", "b"),
            ("ORCXIDE_GITEA_URL", "https://git.example.org:3000/api/v1"),
            ("ORCXIDE_GITEA_TOKEN", "g"),
            ("ORCXIDE_AZURE_DEVOPS_TOKEN", "a"),
        ];
        let (forge, url, authorization) =
            asked("git@bitbucket.org:team/thing.git", &all).expect("Bitbucket");
        assert_eq!(forge, Forge::Bitbucket);
        assert!(
            url.contains("/repositories/team/thing/pullrequests?"),
            "{url}"
        );
        assert_eq!(authorization, "Bearer b");
        let (forge, url, _) = asked("ssh://git@git.example.org/o/n.git", &all).expect("Gitea");
        assert_eq!(forge, Forge::Gitea);
        assert!(
            url.starts_with("https://git.example.org:3000/api/v1/repos/o/n/pulls"),
            "{url}"
        );
        for (address, base) in [
            (
                "https://me@dev.azure.com/org/proj/_git/repo",
                "https://dev.azure.com/org/proj/",
            ),
            (
                "git@ssh.dev.azure.com:v3/org/proj/repo",
                "https://dev.azure.com/org/proj/",
            ),
            (
                "https://org.visualstudio.com/_git/repo",
                "https://org.visualstudio.com/repo/",
            ),
        ] {
            let (forge, url, _) = asked(address, &all).expect("Azure DevOps");
            assert_eq!(forge, Forge::Azure);
            assert!(
                url.starts_with(&format!("{base}_apis/git/repositories/repo/")),
                "{url}"
            );
        }
        for other in [
            "https://github.com/o/n",
            "https://git.example.org.evil.test/o/n",
            "https://bitbucket.org.evil.test/o/n",
            "/home/x/repository",
        ] {
            assert_eq!(asked(other, &all), None, "{other}");
        }
        let without = question("git@bitbucket.org:team/thing", &env(&[])).expect("Bitbucket");
        assert!(
            without
                .1
                .expect_err("no token")
                .contains("ORCXIDE_BITBUCKET")
        );
    }

    /// Answers one request with `body`, and gives back what was asked.
    fn answering(body: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut lines = BufReader::new(stream.try_clone().expect("clone")).lines();
            let mut head = String::new();
            while let Some(Ok(line)) = lines.next() {
                if line.is_empty() {
                    break;
                }
                head.push_str(&line);
                head.push('\n');
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .expect("answer");
            head
        });
        (url, served)
    }

    #[test]
    fn reviews_are_read_over_http() {
        let body = r#"[{"number":7,"title":"Fix","html_url":"https://git.example.org/o/n/pulls/7"},
            {"number":8,"title":"Bad","html_url":"file:///etc/passwd"}]"#;
        let (url, served) = answering(body);
        let pairs = [
            ("ORCXIDE_GITEA_URL", url.as_str()),
            ("ORCXIDE_GITEA_TOKEN", "se\"cret"),
        ];
        let items = list("http://127.0.0.1/o/n.git", &env(&pairs))
            .expect("Gitea")
            .expect("listed");
        let told: Vec<_> = items.iter().map(|i| (i.number, i.title.as_str())).collect();
        assert_eq!(told, [(7, "Fix")]);
        let head = served.join().expect("served");
        assert!(
            head.starts_with("GET /api/v1/repos/o/n/pulls?state=open"),
            "{head}"
        );
        assert!(head.contains("Authorization: token se\"cret\n"), "{head}");
    }
}
