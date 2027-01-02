// The notes on lines of a pull request follow Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/cli/bots/bot-reply-notes.ts
//   src/shared/connectors/connector-review-contract.ts
//   src/shared/connectors/connector-client-limits.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `orcxide bot github ...`, and the looking for comments that ask a bot. Orca's cloud tells it of them; here `gh` is
//! asked for the comments of the repositories that a bot watches, by the daemon.

use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

use jiff::Timestamp;
use orcxide_core::{
    AskedIn, Bot, BotGitHub, Bots, GITHUB_ASK, GITHUB_REPLY_MARK, GitHubAsk, asked_of,
    github_login, github_prompt, github_repository, redact_secrets,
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

/// Where a repository is asked about, with what tells their last looks apart.
const PLACES: [(AskedIn, &str, &str); 3] = [
    (AskedIn::Comment, "", "issues/comments?"),
    (AskedIn::Line, " lines", "pulls/comments?"),
    (AskedIn::Description, " issues", "issues?state=all&"),
];

/// Whose asks a look takes.
struct Looking<'a> {
    bot: &'a Bot,
    /// Every name a bot answers to, to know a request that names none.
    names: &'a [String],
    owner: Option<&'a str>,
}

impl Looking<'_> {
    /// What `bot` is asked by this, if it is: by name, or, as the default bot, by a request of the owner that names
    /// no bot.
    fn asked(
        &self,
        record: &BotGitHub,
        ask: &GitHubAsk,
        handle: &str,
        words: &str,
    ) -> Option<String> {
        let is = |name: &str| handle.eq_ignore_ascii_case(name);
        if is(&self.bot.folder) || is(&self.bot.name) {
            return Some(words.to_owned());
        }
        let owners = self
            .owner
            .is_some_and(|owner| owner.eq_ignore_ascii_case(&ask.author));
        let named = self.names.iter().any(|name| is(name));
        (record.default && owners && !named).then(|| format!("{handle} {words}").trim().to_owned())
    }
}

/// What was written in `repository` since the last look that asks the bot, by those who may; each is remembered, so
/// that it asks once.
fn look(
    gh: &Gh,
    bots: &Bots,
    looking: &Looking<'_>,
    repository: &str,
    start: &mut impl FnMut(&Bot, String) -> Result<(), String>,
) -> Result<(), String> {
    let records = bots.github();
    let folder = &looking.bot.folder;
    let record = records.get(folder)?;
    // A place that was never looked at goes on from where the comments were read.
    let froms = PLACES.map(|(_, key, _)| {
        let seen = record.seen.get(&format!("{repository}{key}"));
        let seen = seen.or_else(|| record.seen.get(repository)).copied();
        seen.map_or(record.since, |seen| seen.max(record.since))
    });
    for ((place, key, path), from) in PLACES.into_iter().zip(froms) {
        let from = Timestamp::from_second(from).map_err(|error| error.to_string())?;
        let question = format!(
            "repos/{repository}/{path}since={from}&sort=updated&direction=asc&per_page=100"
        );
        let written = gh.json(&["api", &question])?;
        let key = format!("{repository}{key}");
        for one in written.as_array().ok_or("gh: not a list")? {
            let now = records.get(folder)?;
            let ask = read_ask(one, place, repository).and_then(|(ask, handle, words)| {
                let words = looking.asked(&now, &ask, &handle, &words)?;
                let new = second(&one["created_at"]).is_some_and(|made| made >= now.since)
                    && now.may_ask(&ask.author, looking.owner)
                    && !now.knows(place, ask.comment);
                new.then_some((ask, words))
            });
            let updated = second(&one["updated_at"]);
            let Some((ask, words)) = ask else {
                records.change(folder, |record| {
                    passed(record, &key, updated);
                    Ok(())
                })?;
                continue;
            };
            take(gh, bots, looking.bot, ask, (&key, updated), &words, start)?;
        }
    }
    Ok(())
}

/// Remember `ask` and start the bot with it.
fn take(
    gh: &Gh,
    bots: &Bots,
    bot: &Bot,
    mut ask: GitHubAsk,
    (key, updated): (&str, Option<i64>),
    words: &str,
    start: &mut impl FnMut(&Bot, String) -> Result<(), String>,
) -> Result<(), String> {
    let issue = format!("repos/{}/issues/{}", ask.repository, ask.number);
    let title = gh.json(&["api", &issue])?;
    // Remembered before it is started, so that it can never start twice.
    ask.id = bots.github().change(&bot.folder, |record| {
        passed(record, key, updated);
        Ok(record.take(ask.clone()))
    })?;
    // What is asked while it is off is past, and is not run later.
    if !bot.settings.paused {
        let title = title["title"].as_str().unwrap_or_default();
        start(bot, github_prompt(&ask, title, words))?;
    }
    Ok(())
}

fn passed(record: &mut BotGitHub, key: &str, updated: Option<i64>) {
    if let Some(updated) = updated {
        let seen = record.seen.entry(key.to_owned()).or_default();
        *seen = updated.max(*seen);
    }
}

/// What was written that asks some bot: the ask, the bot it names and what it says.
fn read_ask(one: &Value, place: AskedIn, repository: &str) -> Option<(GitHubAsk, String, String)> {
    let (handle, words) = asked_of(one["body"].as_str()?)?;
    let last = |url: &str| one[url].as_str()?.rsplit('/').next()?.parse().ok();
    let comment = one["id"].as_u64()?;
    let number = match place {
        AskedIn::Comment => last("issue_url")?,
        AskedIn::Line => last("pull_request_url")?,
        AskedIn::Description => one["number"].as_u64()?,
    };
    let line = one["path"].as_str().map(|path| {
        let line = one["line"]
            .as_u64()
            .or_else(|| one["original_line"].as_u64());
        line.map_or_else(|| path.to_owned(), |line| format!("{path} line {line}"))
    });
    let ask = GitHubAsk {
        id: 0,
        repository: repository.to_owned(),
        number,
        comment,
        author: one["user"]["login"].as_str()?.to_owned(),
        url: one["html_url"].as_str()?.to_owned(),
        replied: false,
        place,
        thread: (place == AskedIn::Line).then(|| one["in_reply_to_id"].as_u64().unwrap_or(comment)),
        line,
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
    let all = bots.list();
    let names: Vec<String> = all
        .iter()
        .flat_map(|bot| [bot.folder.clone(), bot.name.clone()])
        .collect();
    for bot in &all {
        let record = bots.github().get(&bot.folder)?;
        if !record.on || record.repositories.is_empty() {
            continue;
        }
        let gh = Gh::new(gh, bot.home.clone());
        let owner = owner(&gh);
        let mut error = None;
        let looking = Looking {
            bot,
            names: &names,
            owner: owner.as_deref(),
        };
        for repository in &record.repositories {
            // One repository that cannot be asked about does not stop the others.
            if let Err(why) = look(&gh, bots, &looking, repository, &mut start) {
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

/// The most notes of one answer, and the most characters of the path and of the words of each.
const MOST_NOTES: usize = 30;
const PATH_MOST: usize = 256;
const NOTE_MOST: usize = 1_000;

/// A note on a line of the diff of a pull request, as `--note path:line:text` writes it.
#[derive(Debug, PartialEq, Eq)]
struct Note {
    path: String,
    line: u64,
    body: String,
}

fn note(written: &str) -> Result<Note, String> {
    let wrong = || format!("--note \"{written}\" must look like path:line:text.");
    // The path ends at the first colon that a line number and another colon follow.
    let (path, line, body) = written
        .match_indices(':')
        .find_map(|(at, _)| {
            let (line, body) = written[at + 1..].split_once(':')?;
            let numbered = !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit());
            (at > 0 && numbered && !body.trim().is_empty() && !written[..at].contains('\n'))
                .then(|| (&written[..at], line, body))
        })
        .ok_or_else(wrong)?;
    let line = line
        .parse()
        .ok()
        .filter(|&line| line > 0)
        .ok_or_else(wrong)?;
    let long = |text: &str, most: usize| text.encode_utf16().count() > most;
    if long(path, PATH_MOST) || long(body, NOTE_MOST) {
        return Err(format!(
            "Invalid review note: a path has up to {PATH_MOST} characters and a note up to {NOTE_MOST}."
        ));
    }
    Ok(Note {
        path: path.to_owned(),
        line,
        body: redact_secrets(body),
    })
}

/// Post the answer of `bot` to the ask `id`. On a pull request `notes` go on the lines of its diff, with the answer
/// as the review; elsewhere they follow it as `path:line` lines.
fn reply(
    gh: &[String],
    bots: &Bots,
    bot: &Bot,
    id: u64,
    body: &str,
    notes: &[Note],
) -> Result<String, String> {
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
    let posted = post(&gh, &ask, body, notes);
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

/// Write the answer to `ask` on GitHub.
fn post(gh: &Gh, ask: &GitHubAsk, body: &str, notes: &[Note]) -> Result<Vec<u8>, String> {
    let said = redact_secrets(body);
    let (repository, number) = (&ask.repository, ask.number);
    let review = !notes.is_empty() && {
        let issue = gh.json(&["api", &format!("repos/{repository}/issues/{number}")])?;
        !issue["pull_request"].is_null()
    };
    if review {
        let comments: Vec<Value> = notes
            .iter()
            .map(|note| {
                json!({"path": note.path, "line": note.line, "side": "RIGHT",
                    "body": format!("{}\n\n{GITHUB_REPLY_MARK}", note.body)})
            })
            .collect();
        let review = json!({"event": "COMMENT", "body": format!("{said}\n\n{GITHUB_REPLY_MARK}"),
            "comments": comments});
        let path = format!("repos/{repository}/pulls/{number}/reviews");
        return gh.run(
            &["api", "--method", "POST", &path, "--input", "-"],
            Some(&review.to_string()),
        );
    }
    let path = ask.thread.map_or_else(
        || format!("repos/{repository}/issues/{number}/comments"),
        |thread| format!("repos/{repository}/pulls/{number}/comments/{thread}/replies"),
    );
    let mut said = said;
    if !notes.is_empty() {
        said.push('\n');
        for note in notes {
            let _ = write!(said, "\n{}:{} {}", note.path, note.line, note.body);
        }
    }
    let said = format!("{said}\n\n{GITHUB_REPLY_MARK}");
    gh.run(
        &["api", "--method", "POST", &path, "-F", "body=@-"],
        Some(&said),
    )
}

/// Change what `folder` watches and who may ask it, from the words of a command.
pub fn set(bots: &Bots, folder: &str, action: &str, value: Option<&str>) -> Result<(), String> {
    let now = Timestamp::now().as_second();
    // One bot takes the requests that name none.
    if action == "default" {
        for bot in bots.list().iter().filter(|bot| bot.folder != folder) {
            if bots.github().get(&bot.folder)?.default {
                bots.github().change(&bot.folder, |record| {
                    record.default = false;
                    Ok(())
                })?;
            }
        }
    }
    bots.github().change(folder, |record| {
        match (action, value) {
            ("on", None) => {
                if !record.on {
                    record.since = now;
                }
                record.on = true;
            }
            ("off", None) => record.on = false,
            ("default", None) => record.default = true,
            ("undefault", None) => record.default = false,
            ("watch", Some(name)) => {
                let name = github_repository(name)
                    .ok_or_else(|| "A repository is written as owner/name.".to_owned())?;
                if !record.repositories.contains(&name) {
                    // What was said there before is past.
                    for (_, key, _) in PLACES {
                        record.seen.remove(&format!("{name}{key}"));
                    }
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
        ["reply", id, ref options @ ..] => {
            let bot = caller.ok_or("Only a chat of a bot answers what it was asked.")?;
            let mut body = None;
            let mut notes = Vec::new();
            for option in options.chunks(2) {
                match *option {
                    ["--body", value] if body.is_none() => body = Some(value.to_owned()),
                    ["--body-file", value] if body.is_none() => body = Some(read(here, value)?),
                    ["--note", value] => notes.push(note(value)?),
                    _ => return Err(usage()),
                }
            }
            if notes.len() > MOST_NOTES {
                return Err(format!("A reply takes up to {MOST_NOTES} --note."));
            }
            let body = body.ok_or_else(usage)?;
            let id = id.parse().map_err(|_| usage())?;
            writeln!(out, "{}", reply(gh, bots, bot, id, &body, &notes)?).map_err(failed)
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
            if record.default {
                writeln!(out, "takes your requests that name no bot").map_err(failed)?;
            }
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

    /// A bot and a stand-in for `gh`, which answers from files and writes down what is posted.
    fn set_up(name: &str) -> (std::path::PathBuf, Bots, Bot, Vec<String>) {
        let root =
            std::env::temp_dir().join(format!("orcxide-cli-github-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let bots = Bots::new(root.join("bots"));
        let settings = BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        let bot = bots.create("Scout", settings).expect("made");
        let script = root.join("gh");
        let body = format!(
            "cd '{}'\ncase \"$*\" in\n'api user') echo '{{\"login\":\"me\"}}';;\n*POST*) echo \"$4\" >> posted; cat >> posted; echo >> posted;;\n*issues/comments*) cat comments 2>/dev/null || echo '[]';;\n*pulls/comments*) cat lines 2>/dev/null || echo \'[]\';;\n*state=all*) cat issues 2>/dev/null || echo \'[]\';;\n*) echo '{{\"title\":\"A bug\"}}';;\nesac\n",
            root.display()
        );
        std::fs::write(&script, body).expect("script");
        let gh = vec!["/bin/sh".to_owned(), script.display().to_string()];
        (root, bots, bot, gh)
    }

    fn run(
        bots: &Bots,
        gh: &[String],
        caller: Option<&Bot>,
        words: &[&str],
    ) -> Result<String, String> {
        let mut out = Vec::new();
        act(bots, gh, caller, Path::new("/"), words, false, &mut out)
            .map(|()| String::from_utf8(out).expect("text"))
    }

    #[test]
    fn a_comment_of_someone_who_may_ask_starts_the_bot_once_and_is_answered_once() {
        let (root, bots, bot, gh) = set_up("comments");
        let comment = |id: u64, author: &str, at: &str| {
            json!({"id": id, "body": "/orcxide scout fix it", "user": {"login": author},
                "html_url": format!("u/{id}"), "issue_url": "x/issues/7", "created_at": at, "updated_at": at})
        };
        let ask = |words: &[&str], caller: Option<&Bot>| run(&bots, &gh, caller, words);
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
            format!("repos/o/r/issues/7/comments\nDone.\n\n{GITHUB_REPLY_MARK}\n")
        );
        ask(&["deny", "scout", "me"], None).expect("deny");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn notes_go_on_the_lines_of_a_pull_request_and_after_the_words_of_an_issue() {
        assert_eq!(
            note("src/a.rs:4:use `x::y` here").map(|n| (n.path, n.line, n.body)),
            Ok(("src/a.rs".to_owned(), 4, "use `x::y` here".to_owned()))
        );
        for wrong in ["src/a.rs", "src/a.rs:x:no", "a:0:no", "a:4:", ":4:no"] {
            assert!(note(wrong).is_err(), "{wrong}");
        }
        for (name, pull) in [("review", true), ("note-issue", false)] {
            let (root, bots, bot, gh) = set_up(name);
            if pull {
                // The stand-in says of every issue that it is a pull request.
                let script = std::fs::read_to_string(root.join("gh")).expect("script");
                let script = script.replace(
                    r#"{"title":"A bug"}"#,
                    r#"{"title":"A bug","pull_request":{}}"#,
                );
                std::fs::write(root.join("gh"), script).expect("script");
            }
            bots.github()
                .change(&bot.folder, |record| {
                    record.on = true;
                    record.people = vec!["kim".to_owned()];
                    record.take(GitHubAsk {
                        id: 0,
                        repository: "o/r".to_owned(),
                        number: 7,
                        comment: 1,
                        author: "kim".to_owned(),
                        url: "u".to_owned(),
                        replied: false,
                        place: AskedIn::Comment,
                        thread: None,
                        line: None,
                    });
                    Ok(())
                })
                .expect("asked");
            let words = [
                "reply",
                "1",
                "--body",
                "Two things.",
                "--note",
                "a.rs:4:off by one",
            ];
            run(&bots, &gh, Some(&bot), &words).expect("posted");
            let posted = std::fs::read_to_string(root.join("posted")).expect("posted");
            if pull {
                let (path, body) = posted.split_once('\n').expect("two lines");
                assert_eq!(path, "repos/o/r/pulls/7/reviews");
                let review: Value = serde_json::from_str(body.trim()).expect("json");
                assert_eq!(review["event"], "COMMENT");
                assert_eq!(review["comments"][0]["path"], "a.rs");
                assert_eq!(review["comments"][0]["line"], 4);
            } else {
                assert!(
                    posted.starts_with("repos/o/r/issues/7/comments\n"),
                    "{posted}"
                );
                assert!(
                    posted.contains("Two things.\n\na.rs:4 off by one\n"),
                    "{posted}"
                );
            }
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn lines_and_descriptions_ask_too_and_the_default_bot_takes_what_names_none() {
        let (root, bots, bot, gh) = set_up("places");
        let ask = |words: &[&str], caller: Option<&Bot>| run(&bots, &gh, caller, words);
        for words in [
            &["on", "scout"][..],
            &["watch", "scout", "o/r"],
            &["allow", "scout", "kim"],
        ] {
            ask(words, None).expect("set");
        }
        let mut started = Vec::new();

        // A comment on a line, a description, and a request that names no bot.
        let written = |id: u64, author: &str, body: &str| {
            json!({"id": id, "body": body, "user": {"login": author}, "html_url": format!("u/{id}"),
                "created_at": "2100-01-02T00:00:00Z", "updated_at": "2100-01-02T00:00:00Z"})
        };
        let mut line = written(1, "kim", "/orcxide scout why this?");
        line["pull_request_url"] = json!("x/pulls/8");
        line["path"] = json!("src/a.rs");
        line["line"] = json!(4);
        line["in_reply_to_id"] = json!(50);
        let mut described = written(2, "me", "Broken.\n/orcxide please fix");
        described["number"] = json!(9);
        let mut theirs = written(3, "kim", "/orcxide please fix");
        theirs["number"] = json!(10);
        std::fs::write(root.join("lines"), json!([line]).to_string()).expect("written");
        std::fs::write(root.join("issues"), json!([described, theirs]).to_string())
            .expect("written");
        let mut start = |_: &Bot, prompt: String| {
            started.push(prompt);
            Ok(())
        };
        poll(&gh, &bots, &mut start).expect("polled");
        ask(&["default", "scout"], None).expect("default");
        bots.github()
            .change(&bot.folder, |record| {
                record.seen.clear();
                Ok(())
            })
            .expect("looked anew");
        poll(&gh, &bots, &mut start).expect("polled");
        assert_eq!(started.len(), 2, "{started:?}");
        assert!(
            started[0].contains("o/r#8 \"A bug\" at src/a.rs line 4"),
            "{}",
            started[0]
        );
        assert!(
            started[1].contains("Their description follows"),
            "{}",
            started[1]
        );
        assert!(started[1].contains("\nplease fix\n"), "{}", started[1]);
        let number = bots.github().get(&bot.folder).expect("record").asks;
        let number = number
            .iter()
            .find(|one| one.place == AskedIn::Line)
            .expect("line")
            .id;
        ask(
            &["reply", &number.to_string(), "--body", "Because."],
            Some(&bot),
        )
        .expect("posted");
        let posted = std::fs::read_to_string(root.join("posted")).expect("posted");
        assert!(
            posted.starts_with("repos/o/r/pulls/8/comments/50/replies\n"),
            "{posted}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
