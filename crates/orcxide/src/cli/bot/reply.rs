// `bot reply` with a text and files follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/cli/specs/bot-reply.ts
//   src/cli/bots/bot-reply.ts
//   src/cli/bots/bot-reply-choices.ts
//   src/cli/bots/bot-reply-leave-thread.ts
//   src/shared/connectors/connector-leave-thread-copy.ts
//   src/main/telegram/telegram-reply-choices.ts
//   src/main/runtime/rpc/methods/connectors/connector-act-error.ts
//   src/main/connector-cloud/connector-delivery-notes.ts
//   src/shared/connectors/connector-action-metadata.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `orcxide bot reply`: what a bot posts, while it works, into the chat of an app that woke it.

use std::fs;
use std::path::{Path, PathBuf};

use orcxide_core::{Bot, redact_secrets};
use serde_json::json;

use super::item::Caller;
use crate::chat_apps::{App, Connections};
use crate::cli::orca::{Call, Failure, Reply, SPEC, Spec};
use crate::launch::bots_of_user;

/// The most files of one reply.
const MOST_FILES: usize = 10;
/// The most buttons under one reply, and the most characters of each.
const MOST_CHOICES: usize = 10;
const CHOICE_MOST: usize = 75;

pub const SPECS: &[Spec] = &[Spec {
    path: "bot reply",
    summary: "Answer, as this bot, in the chat app that woke it",
    usage: "bot reply [--text <text> | --text-file <path|->] [--note <path:line:text>]... [--file <path>]... [--choice <label>]... [--react <emoji>] [--json]\n       orcxide bot reply --card-file <path|-> [--json]\n       orcxide bot reply --leave-thread [--json]",
    flags: "text text-file file choice note card-file react leave-thread",
    switches: "leave-thread",
    notes: &[
        "For a progress note or a file before your final message, which is sent there for you.",
        "--file attaches a file (up to 10) in the Telegram or Feishu / Lark chat that woke you. Repeat it to send several, with optional --text in the same call. Telegram takes files up to 50 MB, Feishu / Lark up to 30 MB.",
        "--choice puts a button under your --text in the Telegram chat that woke you (up to 10, each up to 75 characters). Repeat it for each option. When someone who can ask you presses one, it comes back to you as their next message, with the label as its text; the first press is the answer and the buttons close.",
        "--note, --card-file and --react are for apps that orcxide has no chat of yet: a Telegram or Feishu / Lark chat takes only --text and --file (Telegram also --text with --choice), and refuses the others without posting. Notes on lines of a pull request go with `orcxide bot github reply --note`.",
        "--leave-thread stops orcxide waking you in the group thread that woke you, until someone @mentions you there (or replies directly to you on Telegram). Only you and only that thread; orcxide posts the confirmation. Use it alone, when the person asking wants you to leave.",
        "Run it from the chat that the app woke: nothing can be posted anywhere else. To write to your owner first, use `orcxide bot post --to owner`.",
    ],
    examples: &["orcxide bot reply --text 'Here is the report.' --file report.pdf"],
    run: |call| {
        let bots =
            bots_of_user().ok_or_else(|| Failure::new("runtime_error", "HOME is not set"))?;
        let caller = Caller::here(&bots, call.here);
        let connections = Connections::of_user(&bots);
        reply(
            &connections,
            caller.bot.as_ref(),
            caller.chat.as_deref(),
            call,
        )
    },
    ..SPEC
}];

fn reply(
    connections: &Connections,
    bot: Option<&Bot>,
    chat: Option<&Path>,
    call: &Call,
) -> Result<Reply, Failure> {
    if call.has("leave-thread") {
        return leave(connections, bot, chat, call);
    }
    combined(call)?;
    let woken = || Failure::argument("Run this from the chat that a chat app woke.");
    let text = match (call.optional("text"), call.optional("text-file")) {
        (Some(_), Some(_)) => {
            return Err(Failure::argument("Use --text or --text-file, not both."));
        }
        (Some(text), None) => text.to_owned(),
        (None, Some(file)) => super::group::read(call.here, file).map_err(Failure::argument)?,
        (None, None) => String::new(),
    };
    let files: Vec<PathBuf> = call
        .all("file")
        .into_iter()
        .map(|file| call.here.join(file))
        .collect();
    if files.len() > MOST_FILES {
        return Err(Failure::argument(format!(
            "A reply takes up to {MOST_FILES} files; send the rest in another reply."
        )));
    }
    notes_are_well_formed(call)?;
    let choices = choices_of(call, !text.trim().is_empty(), !files.is_empty())?;
    let (bot, chat) = bot.zip(chat).ok_or_else(woken)?;
    let app = connections.woken_app(&bot.folder, chat).ok_or_else(woken)?;
    // What the chat of a connector of this computer does not take.
    if ["react", "note", "card-file"]
        .iter()
        .any(|flag| call.has(flag))
        || (app == App::Lark && !choices.is_empty())
    {
        return Err(text_only(app));
    }
    connections
        .queue_reply(
            &bot.folder,
            chat,
            &redact_secrets(text.trim()),
            &files,
            &choices,
        )
        .map_err(Failure::argument)?;
    Ok(Reply {
        result: json!({"status": "queued", "source": app.key(), "files": files.len()}),
        text: format!("Queued for {}.", app.name()),
    })
}

/// What goes with what, checked before anything is read, as Orca does.
fn combined(call: &Call) -> Result<(), Failure> {
    let text = call.has("text") || call.has("text-file");
    if call.has("card-file") {
        if text || ["file", "choice", "note"].iter().any(|flag| call.has(flag)) {
            return Err(Failure::argument(
                "Send the card in a reply of its own; put any words in its text blocks.",
            ));
        }
        if call.has("react") {
            return Err(Failure::argument(
                "Send the card in a reply of its own; use --react separately.",
            ));
        }
        return Ok(());
    }
    let refusal = if call.has("note") {
        if call.has("file") {
            Some("Send line notes and a file in two replies.")
        } else {
            (!text).then_some("Line notes need --text, the review they go with.")
        }
    } else {
        (!text && !call.has("react") && !call.has("file"))
            .then_some("Give --text, --file, --card-file or --react.")
    };
    refusal.map_or(Ok(()), |refusal| Err(Failure::argument(refusal)))
}

fn notes_are_well_formed(call: &Call) -> Result<(), Failure> {
    let formed = |note: &str| {
        // `path:line:text`, where the path may hold colons.
        note.match_indices(':').any(|(at, _)| {
            let (line, body) = note[at + 1..].split_once(':').unwrap_or_default();
            at > 0
                && !line.is_empty()
                && line.bytes().all(|b| b.is_ascii_digit())
                && !body.is_empty()
        })
    };
    let bad = call.all("note").into_iter().find(|note| !formed(note));
    bad.map_or(Ok(()), |note| {
        Err(Failure::argument(format!(
            "--note \"{note}\" must look like path:line:text."
        )))
    })
}

fn text_only(app: App) -> Failure {
    let (name, choice, buttons) = match app {
        App::Telegram => ("Telegram", ", or --text with --choice", ""),
        App::Lark => ("Feishu / Lark", "", "buttons, "),
    };
    Failure::new(
        "local_connector_text_only",
        format!(
            "Nothing was posted: in {name}, `orcxide bot reply` takes --text and --file{choice}. Cards, {buttons}reactions and line notes work in Slack, GitHub and Linear."
        ),
    )
}

/// `--leave-thread`: how it went is all that is said; orcxide posts the confirmation in the thread.
fn leave(
    connections: &Connections,
    bot: Option<&Bot>,
    chat: Option<&Path>,
    call: &Call,
) -> Result<Reply, Failure> {
    let others = ["text", "text-file", "file", "choice", "react"];
    if others.iter().any(|flag| call.has(flag)) {
        return Err(Failure::argument(
            "Use --leave-thread on its own: post anything else in its own reply first.",
        ));
    }
    let (bot, status) = bot
        .zip(chat)
        .ok_or_else(|| Failure::argument("--leave-thread works only in a bot's chat."))?;
    let state = fs::read_to_string(status).unwrap_or_default();
    let working = state.split_whitespace().next() == Some("working");
    let request = crate::said::last_request(status);
    let already = connections
        .leave_thread(&bot.folder, status, working, request.as_deref())
        .map_err(Failure::argument)?;
    let text = if already {
        "You'd already left this thread."
    } else {
        "Left this thread. orcxide will post the confirmation; don't repeat it."
    };
    Ok(Reply {
        result: json!({"ok": true, "already": already}),
        text: text.to_owned(),
    })
}

/// The labels of `--choice`, checked before anything posts, so that a bad one posts nothing.
fn choices_of(call: &Call, text: bool, files: bool) -> Result<Vec<String>, Failure> {
    let choices: Vec<String> = call
        .all("choice")
        .into_iter()
        .map(|choice| redact_secrets(choice.trim()))
        .filter(|choice| !choice.is_empty())
        .collect();
    let refused = |why: String| Err(Failure::argument(why));
    if choices.is_empty() {
        return Ok(choices);
    }
    if !text {
        return refused("--choice needs --text: the question its buttons answer.".to_owned());
    }
    if files {
        return refused("Send --choice in a reply of its own, without --file.".to_owned());
    }
    if choices.len() > MOST_CHOICES {
        return refused(format!("A reply offers up to {MOST_CHOICES} choices."));
    }
    for (at, choice) in choices.iter().enumerate() {
        if choice.encode_utf16().count() > CHOICE_MOST {
            return refused(format!(
                "--choice \"{choice}\" is too long: a button shows up to {CHOICE_MOST} characters."
            ));
        }
        // A press comes back as the label, so two alike couldn't be told apart.
        if choices[..at].contains(choice) {
            return refused("Give each --choice once.".to_owned());
        }
    }
    Ok(choices)
}

#[cfg(test)]
mod tests {
    use orcxide_core::{BotSettings, Bots, SecretTools};

    use super::*;
    use crate::chat_apps::{Connection, Conversation, Running};

    #[test]
    fn a_reply_is_queued_for_the_conversation_that_woke_the_chat() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-reply-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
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
        let bot = bots.create("Scout", settings).expect("made");
        let connections = Connections::new(&bots, SecretTools::default());
        let status = root.join("agent");
        let mut connection = Connection::new(&bot.folder, App::Telegram, "9", "scout_bot");
        connection.conversations.push(Conversation {
            id: "c".to_owned(),
            running: Some(Running {
                terminal: 1,
                daemon: "d".to_owned(),
                status: status.clone(),
            }),
            ..Conversation::default()
        });
        connections
            .change(|list| list.push(connection))
            .expect("kept");
        let report = root.join("report.txt");
        fs::write(&report, "numbers").expect("write");
        let ask = |chat: &Path, words: &[&str]| {
            let call = crate::cli::orca::test_call("bot reply", &root, words);
            reply(&connections, Some(&bot), Some(chat), &call)
        };
        let elsewhere = ask(&root.join("other"), &["--text", "hi"]);
        assert!(elsewhere.is_err(), "not the chat that was woken");
        assert!(ask(&status, &[]).is_err());
        assert!(ask(&status, &["--file", "none"]).is_err());
        assert!(ask(&status, &["--choice", "Yes"]).is_err(), "no question");
        let refused = |words: &[&str]| ask(&status, words).err().expect("refused").message;
        let telegram = "Nothing was posted: in Telegram, `orcxide bot reply` takes --text and --file, or --text with --choice. Cards, reactions and line notes work in Slack, GitHub and Linear.";
        assert_eq!(refused(&["--react", "\u{1f44d}"]), telegram);
        assert_eq!(refused(&["--react", "\u{1f44d}", "--text", "hi"]), telegram);
        assert_eq!(
            refused(&["--note", "a.rs:3:no", "--text", "review"]),
            telegram
        );
        assert_eq!(refused(&["--card-file", "card.json"]), telegram);
        assert!(refused(&["--note", "a.rs:3:no"]).starts_with("Line notes need --text"));
        assert!(refused(&["--note", "a.rs", "--text", "r"]).contains("path:line:text"));
        assert!(refused(&["--card-file", "c", "--text", "r"]).starts_with("Send the card"));
        assert!(
            connections.list()[0].replies.is_empty(),
            "nothing was posted"
        );
        assert!(ask(&status, &["--text", "?", "--choice", "a", "--choice", "a"]).is_err());
        let queued = ask(&status, &["--text", "see", "--file", "report.txt"]).expect("queued");
        assert_eq!(queued.text, "Queued for Telegram.");
        // What is sent is the file as it was when the command was given.
        fs::write(&report, "changed").expect("write");
        let kept = connections.list().remove(0).replies.remove(0);
        assert_eq!(
            (kept.conversation.as_str(), kept.text.as_str()),
            ("c", "see")
        );
        assert_eq!(kept.files[0].name, "report.txt");
        assert_eq!(
            fs::read_to_string(&kept.files[0].copy).expect("copy"),
            "numbers"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
