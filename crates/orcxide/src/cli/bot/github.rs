//! `orcxide bot github ...`, and the looking for comments that ask a bot. Orca's cloud tells it of them; here `gh` is
//! asked for the comments of the repositories that a bot watches, by the daemon.

use std::io::Write;
use std::path::Path;

use jiff::Timestamp;
use orcxide_core::{
    Bot, BotGitHub, Bots, GITHUB_ASK, GITHUB_REPLY_MARK, GitHubAsk, asked_of, github_login,
    github_prompt, github_repository, redact_secrets,
};
use serde_json::{Value, json};

use super::group::read;
use crate::cli::usage;
use crate::github::Gh;

/// The login of whoever `gh` is signed in as: the owner.
pub fn owner(gh: &Gh) -> Option<String> {
    let user = gh.json(&["api", "user"]).ok()?;
    user["login"].as_str().map(str::to_owned)
}

fn second(at: &Value) -> Option<i64> {
    let at: Timestamp = at.as_str()?.parse().ok()?;
    Some(at.as_second())
}

/// The comments of `repository` since the last look that ask `bot`, by those who may; each is remembered, so that it
/// asks once.
fn look(
    gh: &Gh,
    bots: &Bots,
    bot: &Bot,
    owner: Option<&str>,
    repository: &str,
    start: &mut impl FnMut(&Bot, String) -> Result<(), String>,
) -> Result<(), String> {
    let records = bots.github();
    let record = records.get(&bot.folder)?;
    let from = record.seen.get(repository).copied();
    let from = from.map_or(record.since, |seen| seen.max(record.since));
    let from = Timestamp::from_second(from).map_err(|error| error.to_string())?;
    let question = format!(
        "repos/{repository}/issues/comments?since={from}&sort=updated&direction=asc&per_page=100"
    );
    let comments = gh.json(&["api", &question])?;
    for comment in comments.as_array().ok_or("gh: not a list")? {
        let now = records.get(&bot.folder)?;
        let ask = read_ask(comment, repository).filter(|(ask, handle, _)| {
            (handle.eq_ignore_ascii_case(&bot.folder) || handle.eq_ignore_ascii_case(&bot.name))
                && second(&comment["created_at"]).is_some_and(|made| made >= now.since)
                && now.may_ask(&ask.author, owner)
                && !now.knows(ask.comment)
        });
        let updated = second(&comment["updated_at"]);
        let Some((mut ask, _, words)) = ask else {
            records.change(&bot.folder, |record| {
                passed(record, repository, updated);
                Ok(())
            })?;
            continue;
        };
        let issue = format!("repos/{repository}/issues/{}", ask.number);
        let title = gh.json(&["api", &issue])?;
        // Remembered before it is started, so that it can never start twice.
        ask.id = records.change(&bot.folder, |record| {
            passed(record, repository, updated);
            Ok(record.take(ask.clone()))
        })?;
        // What is asked while it is off is past, and is not run later.
        if !bot.settings.paused {
            let title = title["title"].as_str().unwrap_or_default();
            start(bot, github_prompt(&ask, title, &words))?;
        }
    }
    Ok(())
}

fn passed(record: &mut BotGitHub, repository: &str, updated: Option<i64>) {
    if let Some(updated) = updated {
        let seen = record.seen.entry(repository.to_owned()).or_default();
        *seen = updated.max(*seen);
    }
}

/// A comment that asks some bot: the ask, the bot it names and what it says.
fn read_ask(comment: &Value, repository: &str) -> Option<(GitHubAsk, String, String)> {
    let (handle, words) = asked_of(comment["body"].as_str()?)?;
    let number = comment["issue_url"].as_str()?.rsplit('/').next()?;
    let ask = GitHubAsk {
        id: 0,
        repository: repository.to_owned(),
        number: number.parse().ok()?,
        comment: comment["id"].as_u64()?,
        author: comment["user"]["login"].as_str()?.to_owned(),
        url: comment["html_url"].as_str()?.to_owned(),
        replied: false,
    };
    Some((ask, handle, words))
}

/// Look at what every bot that answers on GitHub watches.
pub fn poll(
    gh: &[String],
    bots: &Bots,
    mut start: impl FnMut(&Bot, String) -> Result<(), String>,
) -> Result<(), String> {
    let mut failed = Ok(());
    for bot in bots.list() {
        let record = bots.github().get(&bot.folder)?;
        if !record.on || record.repositories.is_empty() {
            continue;
        }
        let gh = Gh::new(gh, bot.home.clone());
        let owner = owner(&gh);
        let mut error = None;
        for repository in &record.repositories {
            // One repository that cannot be asked about does not stop the others.
            if let Err(why) = look(&gh, bots, &bot, owner.as_deref(), repository, &mut start) {
                error = Some(format!("{repository}: {why}"));
            }
        }
        if let Some(why) = &error {
            failed = Err(format!("{}: {why}", bot.name));
        }
        bots.github().change(&bot.folder, |record| {
            record.error = error;
            Ok(())
        })?;
    }
    failed
}

/// Post the answer of `bot` to the ask `id`.
fn reply(gh: &[String], bots: &Bots, bot: &Bot, id: u64, body: &str) -> Result<String, String> {
    let records = bots.github();
    let gh = Gh::new(gh, bot.home.clone());
    let owner = owner(&gh);
    let body = body.trim();
    if body.is_empty() {
        return Err("the answer is empty".to_owned());
    }
    // Marked as answered first, so that two calls cannot post twice.
    let ask = records.change(&bot.folder, |record| {
        let allowed = record.clone();
        let ask = record.asks.iter_mut().find(|ask| ask.id == id);
        let ask = ask.ok_or_else(|| format!("there is no ask {id} of this bot"))?;
        if !allowed.on || !allowed.may_ask(&ask.author, owner.as_deref()) {
            return Err(format!("@{} may not ask this bot any more", ask.author));
        }
        if ask.replied {
            return Err(format!("ask {id} has been answered already"));
        }
        ask.replied = true;
        Ok(ask.clone())
    })?;
    let path = format!("repos/{}/issues/{}/comments", ask.repository, ask.number);
    let said = format!("{}\n\n{GITHUB_REPLY_MARK}", redact_secrets(body));
    let posted = gh.run(
        &["api", "--method", "POST", &path, "-F", "body=@-"],
        Some(&said),
    );
    if let Err(error) = posted {
        records.change(&bot.folder, |record| {
            record
                .asks
                .iter_mut()
                .filter(|ask| ask.id == id)
                .for_each(|ask| ask.replied = false);
            Ok(())
        })?;
        return Err(error);
    }
    Ok(format!("Posted on {}#{}.", ask.repository, ask.number))
}

/// Change what `folder` watches and who may ask it, from the words of a command.
pub fn set(bots: &Bots, folder: &str, action: &str, value: Option<&str>) -> Result<(), String> {
    let now = Timestamp::now().as_second();
    bots.github().change(folder, |record| {
        match (action, value) {
            ("on", None) => {
                if !record.on {
                    record.since = now;
                }
                record.on = true;
            }
            ("off", None) => record.on = false,
            ("watch", Some(name)) => {
                let name = github_repository(name)
                    .ok_or_else(|| "A repository is written as owner/name.".to_owned())?;
                if !record.repositories.contains(&name) {
                    // What was said there before is past.
                    record.seen.insert(name.clone(), now);
                    record.repositories.push(name);
                }
            }
            ("unwatch", Some(name)) => record.repositories.retain(|had| had != name),
            ("allow", Some(login)) => {
                let login = github_login(login)
                    .ok_or_else(|| "That is not a GitHub username.".to_owned())?;
                if !record.people.iter().any(|p| p.eq_ignore_ascii_case(&login)) {
                    record.people.push(login);
                }
            }
            ("deny", Some(login)) => {
                let login = login.trim_start_matches('@');
                record.people.retain(|p| !p.eq_ignore_ascii_case(login));
            }
            _ => return Err(usage()),
        }
        Ok(())
    })
}

pub fn act(
    bots: &Bots,
    gh: &[String],
    caller: Option<&Bot>,
    here: &Path,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let failed = |error: std::io::Error| error.to_string();
    let find = |name: &str| bots.find(name).map_err(|error| error.to_string());
    match *words {
        ["reply", id, option, value] => {
            let bot = caller.ok_or("Only a chat of a bot answers what it was asked.")?;
            let body = match option {
                "--body" => value.to_owned(),
                "--body-file" => read(here, value)?,
                _ => return Err(usage()),
            };
            let id = id.parse().map_err(|_| usage())?;
            writeln!(out, "{}", reply(gh, bots, bot, id, &body)?).map_err(failed)
        }
        ["show", name] => {
            let bot = find(name)?;
            let record = bots.github().get(&bot.folder)?;
            if as_json {
                return writeln!(out, "{}", json!(record)).map_err(failed);
            }
            let on = if record.on { "on" } else { "off" };
            writeln!(out, "{on}\t{GITHUB_ASK} {}", bot.folder).map_err(failed)?;
            let watched = record.repositories.iter().map(|r| format!("watches\t{r}"));
            let people = record.people.iter().map(|p| format!("may ask\t{p}"));
            watched
                .chain(people)
                .try_for_each(|line| writeln!(out, "{line}").map_err(failed))
        }
        [action, name, ref value @ ..] if value.len() <= 1 => {
            // A bot that could say who may ask it could be talked into letting anyone.
            if caller.is_some() {
                return Err("Who may ask a bot is for its owner to say.".to_owned());
            }
            set(bots, &find(name)?.folder, action, value.first().copied())
        }
        _ => Err(usage()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orcxide_core::{BotNotifications, BotSettings};

    #[test]
    fn a_comment_of_someone_who_may_ask_starts_the_bot_once_and_is_answered_once() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-github-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let bots = Bots::new(root.join("bots"));
        let settings = BotSettings {
            agent: "claude".to_owned(),
            model: None,
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: BotNotifications::default(),
        };
        let bot = bots.create("Scout", settings).expect("made");
        // A stand-in for `gh`, which answers from files and writes down what is posted.
        let script = root.join("gh");
        let body = format!(
            "cd '{}'\ncase \"$*\" in\n'api user') echo '{{\"login\":\"me\"}}';;\n*POST*) echo \"$4\" >> posted; cat >> posted;;\n*issues/comments*) cat comments;;\n*) echo '{{\"title\":\"A bug\"}}';;\nesac\n",
            root.display()
        );
        std::fs::write(&script, body).expect("script");
        let gh = vec!["/bin/sh".to_owned(), script.display().to_string()];
        let comment = |id: u64, author: &str, at: &str| {
            json!({"id": id, "body": "/orcxide scout fix it", "user": {"login": author},
                "html_url": format!("u/{id}"), "issue_url": "x/issues/7", "created_at": at, "updated_at": at})
        };
        let ask = |words: &[&str], caller: Option<&Bot>| {
            let mut out = Vec::new();
            act(&bots, &gh, caller, &root, words, false, &mut out)
                .map(|()| String::from_utf8(out).expect("text"))
        };
        ask(&["on", "scout"], None).expect("on");
        ask(&["watch", "scout", "o/r"], None).expect("watch");
        ask(&["allow", "scout", "@kim"], None).expect("allow");
        assert!(ask(&["allow", "scout", "eve"], Some(&bot)).is_err());
        let comments = json!([
            comment(1, "kim", "2000-01-01T00:00:00Z"),
            comment(2, "eve", "2100-01-01T00:00:00Z"),
            comment(3, "kim", "2100-01-01T00:00:01Z"),
            comment(4, "me", "2100-01-01T00:00:02Z"),
        ]);
        std::fs::write(root.join("comments"), comments.to_string()).expect("written");
        let mut started = Vec::new();
        for _ in 0..2 {
            poll(&gh, &bots, |_, prompt| {
                started.push(prompt);
                Ok(())
            })
            .expect("polled");
        }
        // The old one and the stranger's are passed over.
        assert_eq!(started.len(), 2, "{started:?}");
        assert!(started[0].contains("@kim asked you on GitHub, on o/r#7 \"A bug\""));
        assert!(!root.join("posted").exists());

        ask(&["reply", "1", "--body", "Done."], Some(&bot)).expect("posted");
        assert!(ask(&["reply", "1", "--body", "Again."], Some(&bot)).is_err());
        assert!(ask(&["reply", "9", "--body", "x"], Some(&bot)).is_err());
        assert!(ask(&["reply", "2", "--body", "x"], None).is_err());
        let posted = std::fs::read_to_string(root.join("posted")).expect("posted");
        assert_eq!(
            posted,
            format!("repos/o/r/issues/7/comments\nDone.\n\n{GITHUB_REPLY_MARK}")
        );
        ask(&["deny", "scout", "me"], None).expect("deny");
        let _ = std::fs::remove_dir_all(&root);
    }
}
