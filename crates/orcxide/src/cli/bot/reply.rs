// `bot reply` with a text and files follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/cli/specs/bot-reply.ts
//   src/cli/bots/bot-reply.ts
//   src/shared/connectors/connector-action-metadata.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `orcxide bot reply`: what a bot posts, while it works, into the chat of an app that woke it.

use std::path::{Path, PathBuf};

use orcxide_core::{Bot, redact_secrets};
use serde_json::json;

use super::item::Caller;
use crate::chat_apps::Connections;
use crate::cli::orca::{Call, Failure, Reply, SPEC, Spec};
use crate::launch::bots_of_user;

/// The most files of one reply.
const MOST_FILES: usize = 10;

pub const SPECS: &[Spec] = &[Spec {
    path: "bot reply",
    summary: "Answer, as this bot, in the chat app that woke it",
    usage: "bot reply [--text <text> | --text-file <path|->] [--file <path>]... [--json]",
    flags: "text text-file file",
    notes: &[
        "For a progress note or a file before your final message, which is sent there for you.",
        "--file attaches a file (up to 10) in the Telegram or Feishu / Lark chat that woke you. Repeat it to send several, with optional --text in the same call. Telegram takes files up to 50 MB, Feishu / Lark up to 30 MB.",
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
    let woken = || Failure::argument("Run this from the chat that a chat app woke.");
    let (bot, chat) = bot.zip(chat).ok_or_else(woken)?;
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
    if text.trim().is_empty() && files.is_empty() {
        return Err(Failure::argument("Give --text or --file."));
    }
    if files.len() > MOST_FILES {
        return Err(Failure::argument(format!(
            "Nothing was posted: at most {MOST_FILES} files go with one reply."
        )));
    }
    let app = connections
        .queue_reply(&bot.folder, chat, &redact_secrets(text.trim()), &files)
        .map_err(Failure::argument)?;
    Ok(Reply {
        result: json!({"status": "queued", "source": app.key(), "files": files.len()}),
        text: format!("Queued for {}.", app.name()),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use orcxide_core::{BotSettings, Bots, SecretTools};

    use super::*;
    use crate::chat_apps::{App, Connection, Conversation, Running};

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
