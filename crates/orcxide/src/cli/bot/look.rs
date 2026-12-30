//! `orcxide bot suggest|look-around|look-guard`: what a look suggests, the setting of Look around, and what a look
//! may run.
//!
//! Ported from Orca's `src/cli/specs/bot.ts` and `src/main/bots/bot-look-around-policy.ts` at commit 51bdb5677.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::io::Write;

use orcxide_core::{Bot, Bots, LookEvery, NewSuggestion, look_now, look_tool_refusal};
use serde_json::{Value, json};

use crate::cli::usage;

/// Names the look that a background run is, so that only it suggests.
pub const RUN_KEY: &str = "ORCXIDE_LOOK_RUN";

/// The answer to what Claude says it is about to use; anything that cannot be read is refused.
fn guard(asked: &str) -> String {
    let asked: Value = serde_json::from_str(asked).unwrap_or_default();
    let tool = asked["tool_name"].as_str().unwrap_or_default();
    let refusal = look_tool_refusal(tool, asked["tool_input"]["command"].as_str());
    let decision = if refusal.is_some() { "deny" } else { "allow" };
    let mut answer = json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": decision,
    }});
    if let Some(why) = refusal {
        answer["hookSpecificOutput"]["permissionDecisionReason"] = json!(why);
    }
    answer.to_string()
}

/// `suggest`, `look-around set` and `look-guard`, which Claude asks before each tool of a look.
pub fn run(
    bots: &Bots,
    caller: Option<&Bot>,
    verb: &str,
    rest: &[&str],
    out: &mut impl Write,
) -> Result<(), String> {
    match (verb, rest) {
        ("suggest", _) => {
            let run = std::env::var(RUN_KEY).ok();
            suggest(bots, caller, run.as_deref(), rest, out)
        }
        ("look-around", ["set", rest @ ..]) => set(bots, caller, rest, out),
        ("look-guard", []) => {
            let asked = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
            writeln!(out, "{}", guard(&asked)).map_err(|error| error.to_string())
        }
        _ => Err(usage()),
    }
}

fn suggest(
    bots: &Bots,
    bot: Option<&Bot>,
    run: Option<&str>,
    words: &[&str],
    out: &mut impl Write,
) -> Result<(), String> {
    let (Some(bot), Some(run)) = (bot, run) else {
        return Err("Only a look-around run can suggest next steps.".to_owned());
    };
    let mut new = NewSuggestion::default();
    let mut words = words.iter();
    while let Some(&flag) = words.next() {
        let value = (*words.next().ok_or_else(usage)?).to_owned();
        match flag {
            "--title" => new.title = value,
            "--why" => new.why = value,
            "--ask" => new.ask = value,
            "--link" => new.link = Some(value),
            _ => return Err(usage()),
        }
    }
    let looks = bots.looks();
    looks.change(&bot.folder, |look| look.suggest(run, new, look_now()))?;
    writeln!(out, "Suggested.").map_err(|error| error.to_string())
}

/// `look-around set [--bot <name>] [--on|--off] [--every <preset>] [--weekdays-only|--every-day] [--focus <text>]`.
fn set(
    bots: &Bots,
    caller: Option<&Bot>,
    words: &[&str],
    out: &mut impl Write,
) -> Result<(), String> {
    let mut named = None;
    let (mut on, mut every, mut weekdays, mut focus) = (None, None, None, None);
    let mut words = words.iter();
    while let Some(&flag) = words.next() {
        let mut value = || words.next().copied().ok_or_else(usage);
        match flag {
            "--bot" => named = Some(value()?),
            "--on" => on = Some(true),
            "--off" => on = Some(false),
            "--weekdays-only" => weekdays = Some(true),
            "--every-day" => weekdays = Some(false),
            "--every" => {
                let word = value()?;
                let found = LookEvery::ALL.into_iter().find(|e| e.word() == word);
                let words = LookEvery::ALL.map(LookEvery::word).join(", ");
                every = Some(found.ok_or_else(|| format!("--every: one of {words}"))?);
            }
            "--focus" => focus = Some(value()?.to_owned()),
            _ => return Err(usage()),
        }
    }
    let bot = match named {
        Some(name) => bots.find(name).map_err(|error| super::said(&error))?,
        None => caller
            .cloned()
            .ok_or("Name the bot with --bot: this is not a bot's chat.")?,
    };
    let looks = bots.looks();
    let setting = looks.change(&bot.folder, |look| {
        look.set(
            |setting| {
                setting.on = on.unwrap_or(setting.on);
                setting.every = every.unwrap_or(setting.every);
                setting.weekdays_only = weekdays.unwrap_or(setting.weekdays_only);
                if let Some(focus) = focus {
                    setting.focus = focus;
                }
            },
            look_now(),
        );
        Ok(look.setting.clone())
    })?;
    let state = if setting.on { "on" } else { "off" };
    let days = if setting.weekdays_only {
        "weekdays only"
    } else {
        "every day"
    };
    let focus = if setting.focus.is_empty() {
        String::new()
    } else {
        format!("\nLook for: {}", setting.focus)
    };
    writeln!(
        out,
        "Look around is {state} for {}: {}, {days}.{focus}",
        bot.name,
        setting.every.label()
    )
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use orcxide_core::{BotSettings, Bots, LookEvery};

    use super::{guard, set, suggest};

    #[test]
    fn only_a_look_suggests_and_the_setting_is_changed_by_name() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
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
        let bot = bots.create("scout", settings).expect("bot");
        let words = ["--title", "Review", "--why", "Asked", "--ask", "Review it"];
        let mut out = Vec::new();
        assert!(suggest(&bots, Some(&bot), None, &words, &mut out).is_err());
        assert!(suggest(&bots, Some(&bot), Some("look_1"), &words, &mut out).is_err());
        let run = bots
            .looks()
            .change(&bot.folder, |look| Ok(look.begin(orcxide_core::look_now())))
            .expect("begun");
        suggest(&bots, Some(&bot), Some(&run), &words, &mut out).expect("suggested");
        let off = [
            "--bot", "scout", "--off", "--every", "mornings", "--focus", "CI",
        ];
        set(&bots, None, &off, &mut out).expect("set");
        let look = bots.looks().get(&bot.folder).expect("read");
        assert_eq!(look.suggestions.len(), 1);
        assert!(!look.setting.on);
        assert_eq!(look.setting.every, LookEvery::Mornings);
        assert!(set(&bots, None, &["--on"], &mut out).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_guard_allows_reads_and_refuses_the_rest() {
        let allow = guard(r#"{"tool_name":"Bash","tool_input":{"command":"git status"}}"#);
        assert!(allow.contains(r#""permissionDecision":"allow""#), "{allow}");
        for asked in [
            r#"{"tool_name":"Bash","tool_input":{"command":"rm -r x"}}"#,
            r#"{"tool_name":"Write","tool_input":{}}"#,
            "not json",
        ] {
            let said = guard(asked);
            assert!(said.contains(r#""permissionDecision":"deny""#), "{said}");
        }
    }
}
