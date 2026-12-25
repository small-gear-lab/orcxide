//! What the hook of the agent of a bot's Home Chat gives it to read: the notes of the automation results that arrived,
//! once, with what it is told next. Claude Code and Codex add what their `UserPromptSubmit` hook prints to what the
//! model reads.

use std::path::Path;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{Bots, ChatResults, HomeChat, result_preamble};
use serde_json::Value;

/// What to print for the hook with `input`, of the agent of the bot in `folder` that reports in `status`.
pub fn context(bots: &Bots, folder: &str, status: &Path, input: &str) -> Option<String> {
    let payload: Value = serde_json::from_str(input).ok()?;
    let field = |name| payload.get(name).and_then(Value::as_str);
    let event = field("hook_event_name")?;
    let cleared = event == "SessionStart" && field("source") == Some("clear");
    if event != "UserPromptSubmit" && !cleared {
        return None;
    }
    let bot = bots.get(folder).ok()?;
    let home = HomeChat::read(&bot.home)?;
    let session = field("session_id");
    if home.tab.as_deref() != Some(status)
        && (session.is_none() || home.session.as_deref() != session)
    {
        return None;
    }
    let results = ChatResults::new(&bot.home);
    let told = |error: std::io::Error| eprintln!("orcxide: {}: {error}", bot.home.display());
    if cleared {
        results.clear().map_err(told).ok()?;
        return None;
    }
    let notes = results.read_now().map_err(told).ok()?;
    (!notes.is_empty()).then(|| result_preamble(&notes, when))
}

/// When a note arrived, as the agent reads it.
fn when(at: i64) -> String {
    Timestamp::from_second(at).map_or_default(|at| {
        TimeZone::system()
            .to_datetime(at)
            .strftime("%F %R")
            .to_string()
    })
}

#[cfg(test)]
mod tests {
    use orcxide_core::{BotNotifications, BotSettings, ResultNote};
    use serde_json::json;

    use super::*;

    #[test]
    fn the_home_chat_reads_the_notes_once_and_no_other_chat_does() {
        let root = std::env::temp_dir().join(format!("orcxide-bot-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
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
        let bot = bots.create("Scout", settings).expect("bot");
        let status = root.join("status-1");
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "session_id": "s1"}).to_string();
        let say = |status: &Path, input: &str| context(&bots, &bot.folder, status, input);
        let results = ChatResults::new(&bot.home);
        let leave = |run: &str| {
            let note = ResultNote {
                run: run.to_owned(),
                automation: "nightly".to_owned(),
                finished: true,
                result: "All is well.".to_owned(),
                ..ResultNote::default()
            };
            results.leave(note).expect("left");
        };
        leave("1");
        // No Home Chat yet.
        assert_eq!(say(&status, &prompt), None);
        let home = HomeChat {
            agent: "claude".to_owned(),
            tab: Some(status.clone()),
            session: None,
        };
        home.write(&bot.home).expect("kept");
        assert_eq!(say(&root.join("status-2"), &prompt), None);
        assert_eq!(say(&status, r#"{"hook_event_name": "PreToolUse"}"#), None);
        let read = say(&status, &prompt).expect("read");
        assert!(read.contains("nightly, finished: All is well.]"), "{read}");
        assert_eq!(say(&status, &prompt), None);
        leave("2");
        let clear = json!({"hook_event_name": "SessionStart", "source": "clear"}).to_string();
        assert_eq!(say(&status, &clear), None);
        assert_eq!(say(&status, &prompt), None);
        assert_eq!(results.notes()[1].seen, orcxide_core::NoteSeen::Cleared);
        let _ = std::fs::remove_dir_all(&root);
    }
}
