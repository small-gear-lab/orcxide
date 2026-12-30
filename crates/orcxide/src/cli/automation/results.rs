// Where the result of a run of a bot's automation goes follows Orca (https://github.com/stablyai/orca), commit
// 1809e79ac12c:
//   src/main/bots/runs/bot-run-results.ts
//   src/main/bots/runs/bot-run-result-note.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! When a run of a bot's automation ends, its last message goes to the bot's Home Chat: as a note that the agent reads
//! with what it is told next, or typed there when the bot is to react to it.

use std::path::Path;

use jiff::Timestamp;
use orcxide_core::{
    Bots, ChatResults, GITHUB_REPLY_MARK, ResultNote, is_quiet_bot_reply, redact_secrets,
};

use super::agent::{self, Context};
use crate::automations::{Automation, Ended, ResultsTo, RunsIn, Store};
use crate::github::Gh;
use crate::result_places::{self, Channels};
use crate::said::Said;

/// The start of the keys of what a run has to type into the Home Chat.
pub const RUN_KEY: &str = "run:";

/// How a run ended.
#[derive(Clone, Copy)]
pub enum How<'a> {
    /// With the last message of the agent.
    Completed(&'a str),
    /// Without finishing, after this message or none.
    Unfinished(&'a str, &'static str),
    CouldNotStart(&'a str),
}

/// Leave what the run `id` of `automation` has to say, when it is a bot's.
pub fn deliver(bots: &Bots, automation: &Automation, id: &str, how: How) {
    let Some(bot) = bots.of_home(&automation.directory) else {
        return;
    };
    // A run in the Home Chat has left its result there already.
    if automation.runs_in == RunsIn::Chat && !matches!(how, How::CouldNotStart(_)) {
        return;
    }
    let results = ChatResults::new(&bot.home);
    let note = |finished, result: String| {
        results.leave(ResultNote {
            run: id.to_owned(),
            automation: automation.name.clone(),
            event: automation.on.is_some(),
            finished,
            result,
            at: Timestamp::now().as_second(),
            ..ResultNote::default()
        })
    };
    let left = match how {
        // What went wrong is said also when results go nowhere.
        How::CouldNotStart(why) => note(false, why.to_owned()),
        How::Unfinished(said, outcome) => {
            let said = said.trim();
            let why = format!("The bot's turn ended without finishing ({outcome}).");
            note(
                false,
                if said.is_empty() {
                    why
                } else {
                    said.to_owned()
                },
            )
        }
        How::Completed(said) => {
            let said = said.trim();
            if is_quiet_bot_reply(said) || automation.results_to == ResultsTo::None {
                return;
            }
            if said.is_empty() {
                let why = "The bot's turn ended with no message to deliver.";
                note(false, why.to_owned())
            } else if automation.results_to == ResultsTo::React {
                let words = format!("Result of \"{}\":\n\n{said}", automation.name);
                results.owe(id, &words)
            } else {
                note(true, said.to_owned())
            }
        }
    };
    // The run is over either way, and its history says how it ended.
    if let Err(error) = left {
        super::complain(&format!("{}: {error}", automation.name));
    }
}

/// Send what a run said to the owner, a channel or a Linear issue, when that is where its results go. What cannot
/// be sent is left for the bot's Home Chat, with why.
fn send_elsewhere(bots: &Bots, automation: &Automation, id: &str, said: &str) -> bool {
    let to = automation.results_to;
    if !matches!(
        to,
        ResultsTo::Owner | ResultsTo::Channel | ResultsTo::Linear
    ) {
        return false;
    }
    let said = said.trim();
    if is_quiet_bot_reply(said) {
        return true;
    }
    let (Some(bot), false) = (bots.of_home(&automation.directory), said.is_empty()) else {
        // Told in the Chat that there was no message.
        return false;
    };
    let name = match to {
        ResultsTo::Owner => result_places::OWNER,
        _ => automation.send_to.as_deref().unwrap_or_default(),
    };
    let text = format!("{}: {}\n\n{said}", bot.name, automation.name);
    let sent = if to == ResultsTo::Linear {
        result_places::comment(&crate::cli::orca::environment, name, &text)
    } else {
        channels(&bot.home).post(name, &text)
    };
    if let Err(error) = sent {
        let why = format!("The result could not be sent to {name} ({error}).\n\n{said}");
        deliver(bots, automation, id, How::Unfinished(&why, "not posted"));
    }
    true
}

fn channels(home: &Path) -> Channels {
    #[cfg(test)]
    if let Some(channels) = tests::channels(home) {
        return channels;
    }
    Channels::of_user(home)
}

/// Post what a run said as a comment on the issue or pull request of its event. What cannot be posted is left for
/// the bot's Home Chat, with why.
fn answer_thread(
    gh: &[String],
    bots: &Bots,
    automation: &Automation,
    id: &str,
    url: &str,
    said: &str,
) {
    let said = said.trim();
    if is_quiet_bot_reply(said) || said.is_empty() {
        return;
    }
    let Some(bot) = bots.of_home(&automation.directory) else {
        return;
    };
    let posted = thread_of(url)
        .ok_or_else(|| format!("{url} is not an issue or pull request"))
        .and_then(|(repository, number)| {
            let path = format!("repos/{repository}/issues/{number}/comments");
            // The mark keeps the comment from starting anything.
            let body = format!("{}\n\n{GITHUB_REPLY_MARK}", redact_secrets(said));
            Gh::new(gh, bot.home.clone()).run(
                &["api", "--method", "POST", &path, "-F", "body=@-"],
                Some(&body),
            )
        });
    if let Err(error) = posted {
        let why = format!("The result could not be posted on {url} ({error}).\n\n{said}");
        deliver(bots, automation, id, How::Unfinished(&why, "not posted"));
    }
}

/// `owner/repo` and the number in the address of an issue, a pull request or a comment on one.
fn thread_of(url: &str) -> Option<(String, u64)> {
    let page = url.split(['#', '?']).next()?;
    let path = page.strip_prefix("https://")?.split_once('/')?.1;
    let parts: Vec<&str> = path.split('/').collect();
    let [owner, repository, "issues" | "pull", number] = parts[..] else {
        return None;
    };
    let plain = |part: &str| {
        !part.starts_with(['-', '.'])
            && !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    let number = number.parse().ok()?;
    (plain(owner) && plain(repository)).then(|| (format!("{owner}/{repository}"), number))
}

/// The run `id` in the terminal `terminal` of the automation `name` is over.
pub(super) fn finished(
    bots: Option<&Bots>,
    store: &Store,
    context: &Context,
    name: &str,
    id: &str,
    terminal: Option<u64>,
    ended: Ended,
) -> Result<(), String> {
    let Some(bots) = bots else {
        return Ok(());
    };
    let all = store.automations()?;
    let Some(automation) = all.iter().find(|a| a.name == name) else {
        return Ok(());
    };
    let status = terminal.and_then(|terminal| agent::status_file(context, terminal));
    let said = match status.as_deref().and_then(Said::read) {
        Some(Said::Reply(said)) => said,
        _ => String::new(),
    };
    if ended == Ended::Completed && automation.results_to == ResultsTo::Thread {
        let history = store.history()?;
        let runs = history.runs.get(name).into_iter().flatten();
        let url = runs
            .filter(|run| run.id == id)
            .find_map(|run| run.event.clone());
        if let Some(url) = url {
            answer_thread(&Gh::program(), bots, automation, id, &url, &said);
            return Ok(());
        }
    }
    if ended == Ended::Completed && send_elsewhere(bots, automation, id, &said) {
        return Ok(());
    }
    let how = match ended {
        Ended::Completed => How::Completed(&said),
        Ended::Failed => How::Unfinished(&said, "failed"),
        Ended::Closed => How::Unfinished(&said, "interrupted"),
    };
    deliver(bots, automation, id, how);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use orcxide_core::BotSettings;

    #[test]
    fn only_an_issue_or_pull_request_of_github_is_answered_on() {
        assert_eq!(
            thread_of("https://github.com/o/r/pull/7#issuecomment-1"),
            Some(("o/r".to_owned(), 7))
        );
        assert_eq!(
            thread_of("https://github.com/o/r/issues/3"),
            Some(("o/r".to_owned(), 3))
        );
        for bad in [
            "https://github.com/o/r/deployments",
            "https://github.com/o/r/security/dependabot/3",
            "https://github.com/-o/r/issues/3",
            "o/r#3",
        ] {
            assert_eq!(thread_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_result_is_a_note_unless_the_bot_is_to_react_or_has_nothing_to_say() {
        let root = std::env::temp_dir().join(format!("orcxide-run-results-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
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
            notifications: orcxide_core::BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        let bots = Bots::new(root.join("bots"));
        let bot = bots.create("Scout", settings).expect("bot");
        let store = Store::new(root.join("store"));
        let add = |name: &str, options: &[&str]| {
            let mut all = vec!["--schedule", "0 3 * * *", "--prompt", "look"];
            all.extend(options);
            super::super::add(&store, &bot.home, name, &all).expect("added");
            let all = store.automations().expect("read");
            all.into_iter().find(|a| a.name == name).expect("there")
        };
        let quiet = add("plain", &[]);
        let add_event = |options: &[&str]| {
            let mut all = vec!["--prompt", "look"];
            all.extend(options);
            super::super::add(&store, &bot.home, "thread", &all).expect("added");
            let all = store.automations().expect("read");
            all.into_iter().find(|a| a.name == "thread").expect("there")
        };
        let results = ChatResults::new(&bot.home);
        deliver(&bots, &quiet, "1", How::Completed("**NO_REPLY**"));
        assert_eq!(results.notes(), []);
        deliver(&bots, &quiet, "2", How::Completed("All is well.\n"));
        deliver(&bots, &quiet, "3", How::Completed("  "));
        deliver(&bots, &quiet, "4", How::Unfinished("", "failed"));
        let notes = results.notes();
        let said: Vec<(&str, bool)> = notes
            .iter()
            .map(|n| (n.result.as_str(), n.finished))
            .collect();
        assert_eq!(
            said,
            [
                ("All is well.", true),
                ("The bot's turn ended with no message to deliver.", false),
                ("The bot's turn ended without finishing (failed).", false),
            ]
        );

        // Nowhere takes no result, and still the news that it failed.
        let nowhere = add("nowhere", &["--results-to", "none"]);
        deliver(&bots, &nowhere, "5", How::Completed("unheard"));
        deliver(&bots, &nowhere, "6", How::CouldNotStart("no agent"));
        assert_eq!(results.notes().len(), 4);

        let reacts = add("reacts", &["--let-react"]);
        deliver(&bots, &reacts, "7", How::Completed("Two PRs wait."));
        assert_eq!(results.notes().len(), 4);
        assert_eq!(
            results.owed()[0].words,
            "Result of \"reacts\":\n\nTwo PRs wait."
        );

        // A thread gets the comment, redacted and marked; what cannot be posted is told in the chat.
        let thread = add_event(&["--on", "github.pr_merged", "--results-to", "thread"]);
        let said = root.join("posted");
        let gh: Vec<String> = [
            "sh",
            "-c",
            "printf '%s\\n' \"$@\" > \"$0\"; cat >> \"$0\"",
            &said.display().to_string(),
        ]
        .map(str::to_owned)
        .to_vec();
        let url = "https://github.com/o/r/pull/7";
        // Put together here, so that no scanner takes it for a real one.
        let secret = format!("ghp_{}", "0123456789".repeat(4));
        answer_thread(&gh, &bots, &thread, "t", url, &format!("Done {secret}"));
        let posted = std::fs::read_to_string(&said).expect("posted");
        assert!(posted.contains("repos/o/r/issues/7/comments"), "{posted}");
        assert!(posted.contains(GITHUB_REPLY_MARK) && !posted.contains("ghp_0123456789"));
        assert_eq!(results.notes().len(), 4);
        answer_thread(&["false".to_owned()], &bots, &thread, "t", url, "Unsent.");
        let notes = results.notes();
        assert_eq!(notes.len(), 5);
        assert!(notes[4].result.contains("could not be posted"), "{notes:?}");

        let chat = add("chat", &["--runs-in", "chat"]);
        deliver(&bots, &chat, "8", How::Completed("already there"));
        assert_eq!((results.notes().len(), results.owed().len()), (5, 1));
        // What is of no bot leaves nothing.
        let mut other = chat;
        other.directory = root.clone();
        deliver(&bots, &other, "9", How::CouldNotStart("x"));
        assert_eq!(results.notes().len(), 5);
        let _ = std::fs::remove_dir_all(&root);
    }

    thread_local! {
        static KEYRING: std::cell::RefCell<Option<orcxide_core::SecretTools>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn channels(home: &Path) -> Option<Channels> {
        let secrets = KEYRING.with(|kept| kept.borrow().clone())?;
        Some(Channels::new(
            home.to_path_buf(),
            secrets,
            vec!["curl".into()],
        ))
    }

    #[cfg(unix)]
    #[test]
    fn a_result_is_sent_to_the_channel_and_told_in_the_chat_when_it_cannot_be() {
        let root = std::env::temp_dir().join(format!("orcxide-run-send-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let secrets = crate::bot_tool_oauth::tests::keyring(&root);
        KEYRING.with(|kept| *kept.borrow_mut() = Some(secrets.clone()));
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
            notifications: orcxide_core::BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        let bot = bots.create("Scout", settings).expect("bot");
        let (at, asked) = crate::mcp_bridge::tests::stand_in(|request| {
            let status = if request.line.contains("/gone") {
                "404 Not Found"
            } else {
                "200 OK"
            };
            (status.into(), String::new(), String::new())
        });
        let channels = channels(&bot.home).expect("stand-in");
        channels.add("team", &format!("{at}/team")).expect("kept");
        channels.add("old", &format!("{at}/gone")).expect("kept");
        assert!(channels.add("bad name", &at).is_err());
        assert!(channels.add("plain", "http://example.com").is_err());
        assert_eq!(channels.names(), ["team", "old"]);
        let store = Store::new(root.join("store"));
        let add = |name: &str, to: &str| {
            let all = [
                "--schedule",
                "0 3 * * *",
                "--prompt",
                "look",
                "--results-to",
                to,
            ];
            super::super::add(&store, &bot.home, name, &all)?;
            let all = store.automations()?;
            all.into_iter()
                .find(|a| a.name == name)
                .ok_or_else(|| "gone".to_owned())
        };
        assert!(add("no", "channel:nowhere").is_err());
        assert!(add("no", "owner").is_err());
        assert!(add("no", "linear:ENG").is_err());
        let sent = add("sent", "channel:team").expect("added");
        assert!(send_elsewhere(&bots, &sent, "1", "Two wait."));
        let body = asked.lock().expect("asked")[0].body.clone();
        assert!(body.contains("Scout: sent\\n\\nTwo wait."), "{body}");
        assert_eq!(ChatResults::new(&bot.home).notes(), []);
        let lost = add("lost", "channel:old").expect("added");
        assert!(send_elsewhere(&bots, &lost, "2", "Unsent."));
        let notes = ChatResults::new(&bot.home).notes();
        assert!(
            notes[0].result.contains("could not be sent to old"),
            "{notes:?}"
        );
        channels.remove("old").expect("removed");
        assert_eq!(channels.names(), ["team"]);
        channels.forget();
        assert_eq!(channels.names(), Vec::<String>::new());
        KEYRING.with(|kept| *kept.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
