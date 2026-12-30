//! `orcxide bot import sources|read|plan|done`: what a bot that takes one over from another app runs.
//!
//! Ported from Orca's `src/cli/bots/bot-import.ts` and `src/shared/bots/bot-import-cards.ts` at commit f1b33602821c.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::io::{Read as _, Write};
use std::path::Path;

use orcxide_core::{
    Bots, CardKind, ImportDone, ImportPlan, ImportedFrom, PlanItem, filtered_for_import,
    import_sources, read_for_import,
};
use serde_json::json;

use super::item::Caller;
use super::keep_card;
use crate::cli::usage;

/// What a command that put a card in the chat says.
const PLAN_SHOWN: &str = "Your owner now sees the plan as a card in this chat, with a checkbox on each item that \
    comes over. End your turn and wait for their answer; write nothing until then.";
const DONE_SHOWN: &str = "Your owner now sees the summary card. Next, offer what needs connecting, one card each, \
    and say in one line to turn the schedules on once the old bot is off.";

const PLAN_GROUPS: [(&str, &str); 4] = [
    ("comes", "Comes over:"),
    ("changed", "Comes over with changes:"),
    ("already", "Already here:"),
    ("stays", "Stays in"),
];
const DONE_KINDS: [&str; 6] = [
    "soul",
    "memory",
    "abilities",
    "automations",
    "tools",
    "other",
];

fn line(field: &str, text: &str, longest: usize) -> Result<(), String> {
    let long = text.trim().chars().count();
    if long == 0 || long > longest {
        return Err(format!("{field}: 1 to {longest} characters"));
    }
    Ok(())
}

/// The plan as the lines that the bot shows its owner.
fn plan_text(plan: &ImportPlan) -> Result<String, String> {
    line("app", &plan.app, 60)?;
    line("name", &plan.name, 120)?;
    if plan.items.is_empty() || plan.items.len() > 40 {
        return Err("items: 1 to 40 of them".to_owned());
    }
    for item in &plan.items {
        line("what", &item.what, 120)?;
        line("why", &item.why, 240)?;
        if let Some(to) = &item.to {
            line("to", to, 80)?;
        }
        if !PLAN_GROUPS.iter().any(|(group, _)| *group == item.group) {
            return Err(format!(
                "group: comes, changed, already or stays, not {}",
                item.group
            ));
        }
    }
    let mut lines = vec![format!("Import plan: {} from {}", plan.name, plan.app)];
    for (group, title) in PLAN_GROUPS {
        let items: Vec<&PlanItem> = plan.items.iter().filter(|i| i.group == group).collect();
        if items.is_empty() {
            continue;
        }
        lines.push(if group == "stays" {
            format!("{title} {}:", plan.app)
        } else {
            title.to_owned()
        });
        lines.extend(items.iter().map(|item| {
            let to = item.to.as_ref().map(|to| format!(" → {to}"));
            format!("- {}{}: {}", item.what, to.unwrap_or_default(), item.why)
        }));
    }
    lines.push("Answer in this chat: import, or what to leave out.".to_owned());
    Ok(lines.join("\n"))
}

fn done_text(done: &ImportDone) -> Result<String, String> {
    line("app", &done.app, 60)?;
    line("name", &done.name, 120)?;
    if done.created.len() > 12 || done.stayed.len() > 12 || done.paused > 500 {
        return Err("at most 12 created, 12 stayed and 500 paused".to_owned());
    }
    let mut lines = vec![format!("{} came over from {}.", done.name, done.app)];
    for entry in &done.created {
        line("what", &entry.what, 80)?;
        if !DONE_KINDS.contains(&entry.kind.as_str()) {
            return Err(format!("kind: {}", DONE_KINDS.join(", ")));
        }
        let detail = entry.detail.as_ref().map(|d| format!(": {d}"));
        lines.push(format!("- {}{}", entry.what, detail.unwrap_or_default()));
    }
    if !done.stayed.is_empty() {
        let stayed = done.stayed.join(", ");
        lines.push(format!("Stayed in {}: {stayed}.", done.app));
    }
    if done.paused > 0 {
        lines.push(format!(
            "Turn the automations on once the old bot is switched off in {}.",
            done.app
        ));
    }
    Ok(lines.join("\n"))
}

fn card<T: serde::de::DeserializeOwned>(here: &Path, path: &str) -> Result<T, String> {
    let text =
        std::fs::read_to_string(here.join(path)).map_err(|_| format!("Can't read {path}."))?;
    serde_json::from_str(&text).map_err(|error| format!("{path}: {error}"))
}

/// `words` follow `bot import`. `caller` is the bot that runs this; `home` and `variable` tell where other apps are.
pub fn run(
    bots: &Bots,
    from: &Caller,
    here: &Path,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let failed = |error: std::io::Error| error.to_string();
    let caller = || {
        from.bot
            .as_ref()
            .ok_or_else(|| "Run this from a bot's chat.".to_owned())
    };
    // Where a chat shows cards, the card is the answer's place; elsewhere the lines are printed.
    let shown = |card: CardKind, said: &str, lines: String| {
        if from.chat.is_none() {
            return lines;
        }
        keep_card(from.bot.as_ref(), from.chat.clone(), card);
        said.to_owned()
    };
    let text = match *words {
        ["sources"] => {
            let home = std::env::home_dir().ok_or("there is no home directory")?;
            let found = import_sources(&home, &|name| std::env::var(name).ok());
            sources_text(bots, &found, as_json)
        }
        // What a command pipes in is filtered as a file is.
        ["read", "--path" | "--file", "-"] | ["read", "-"] => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).map_err(failed)?;
            filtered_for_import(&text)
        }
        ["read", "--path" | "--file", path] | ["read", path] => read_for_import(&here.join(path))?,
        ["plan", "--file", path] => {
            caller()?;
            let plan: ImportPlan = card(here, path)?;
            let lines = plan_text(&plan)?;
            shown(CardKind::ImportPlan(plan), PLAN_SHOWN, lines)
        }
        ["done", "--file", path] => {
            caller()?;
            let done: ImportDone = card(here, path)?;
            let lines = done_text(&done)?;
            shown(CardKind::ImportDone(done), DONE_SHOWN, lines)
        }
        _ => return Err(usage()),
    };
    writeln!(out, "{text}").map_err(failed)
}

/// The bots other apps keep, each with the bot an earlier import made from it.
fn sources_text(bots: &Bots, found: &[orcxide_core::ImportCandidate], as_json: bool) -> String {
    let made: Vec<(String, ImportedFrom)> = bots
        .list()
        .into_iter()
        .filter_map(|bot| Some((bot.name, ImportedFrom::of_home(&bot.home)?)))
        .collect();
    let earlier = |one: &orcxide_core::ImportCandidate| {
        made.iter()
            .find(|(_, from)| (from.app, &from.path) == (one.app, &one.folder))
            .map(|(name, _)| name.clone())
    };
    if as_json {
        let list: Vec<_> = found
            .iter()
            .map(|one| {
                json!({"app": one.app, "agent": one.agent, "name": one.name, "folder": one.folder,
                    "importedAs": earlier(one)})
            })
            .collect();
        return json!(list).to_string();
    }
    if found.is_empty() {
        return "No OpenClaw, Hermes or OpenBot bots on this computer.".to_owned();
    }
    let lines = found.iter().map(|one| {
        let imported = earlier(one).map(|name| format!("  imported as {name}"));
        format!(
            "{}  {}  agent: {}  folder: {}{}",
            one.app.label(),
            one.name,
            one.agent,
            one.folder.display(),
            imported.unwrap_or_default()
        )
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use orcxide_core::{Bot, ImportApp};

    use super::*;

    #[test]
    fn a_plan_is_checked_and_printed_only_for_a_bot() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let bots = Bots::new(root.join("bots"));
        let bot = super::super::create(&bots, None, &root, "new", &[]).expect("made");
        std::fs::write(
            root.join("plan.json"),
            r#"{"app":"OpenClaw","name":"Molty","items":[
                {"group":"stays","what":"Discord","why":"Not here."},
                {"group":"comes","what":"Who Molty is","to":"Soul","why":"From its files."}]}"#,
        )
        .expect("written");
        let ask = |caller: Option<&Bot>, words: &[&str]| {
            let from = Caller {
                bot: caller.cloned(),
                chat: None,
                store: None,
                gh: Vec::new(),
                chats: None,
            };
            let mut out = Vec::new();
            run(&bots, &from, &root, words, false, &mut out)
                .map(|()| String::from_utf8_lossy(&out).into_owned())
        };
        let plan = ["plan", "--file", "plan.json"];
        assert!(ask(None, &plan).is_err());
        let said = ask(Some(&bot), &plan).expect("printed");
        assert!(
            said.contains("Comes over:\n- Who Molty is → Soul: From its files."),
            "{said}"
        );
        assert!(said.contains("Stays in OpenClaw:\n- Discord"), "{said}");
        std::fs::write(
            root.join("done.json"),
            r#"{"app":"OpenClaw","name":"Molty","created":[{"kind":"keys","what":"x"}],"stayed":[],"paused":0}"#,
        )
        .expect("written");
        assert!(ask(Some(&bot), &["done", "--file", "done.json"]).is_err());
        std::fs::write(root.join(".env"), "A=1").expect("written");
        assert!(ask(None, &["read", ".env"]).is_err());

        let mut from = ImportedFrom {
            app: ImportApp::Openclaw,
            path: root.join("old"),
            agent: None,
            files: Vec::new(),
            name: "Molty".to_owned(),
            reply: false,
        };
        from.furnish(&bot.home, "").expect("furnished");
        let found = [orcxide_core::ImportCandidate {
            app: ImportApp::Openclaw,
            agent: "main".to_owned(),
            name: "Molty".to_owned(),
            folder: root.join("old"),
        }];
        assert!(sources_text(&bots, &found, false).ends_with("imported as new"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
