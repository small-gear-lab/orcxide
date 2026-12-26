// Where the result of a run of a bot's automation goes follows Orca (https://github.com/stablyai/orca), commit
// 1809e79ac12c:
//   src/main/bots/runs/bot-run-results.ts
//   src/main/bots/runs/bot-run-result-note.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! When a run of a bot's automation ends, its last message goes to the bot's Home Chat: as a note that the agent reads
//! with what it is told next, or typed there when the bot is to react to it.

use jiff::Timestamp;
use orcxide_core::{Bots, ChatResults, ResultNote, is_quiet_bot_reply};

use super::agent::{self, Context};
use crate::automations::{Automation, Ended, ResultsTo, RunsIn, Store};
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
    fn a_result_is_a_note_unless_the_bot_is_to_react_or_has_nothing_to_say() {
        let root = std::env::temp_dir().join(format!("orcxide-run-results-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let settings = BotSettings {
            agent: "claude".to_owned(),
            model: None,
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: orcxide_core::BotNotifications::default(),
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

        let chat = add("chat", &["--runs-in", "chat"]);
        deliver(&bots, &chat, "8", How::Completed("already there"));
        assert_eq!((results.notes().len(), results.owed().len()), (4, 1));
        // What is of no bot leaves nothing.
        let mut other = chat;
        other.directory = root.clone();
        deliver(&bots, &other, "9", How::CouldNotStart("x"));
        assert_eq!(results.notes().len(), 4);
        let _ = std::fs::remove_dir_all(&root);
    }
}
