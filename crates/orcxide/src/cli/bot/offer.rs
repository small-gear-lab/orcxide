//! `orcxide bot create --offer`: a bot proposes a new one, on a card in its chat.
//!
//! Ported from Orca's `src/cli/specs/bot.ts` and `src/shared/bots/create/bot-proposal.ts` at commit 51bdb5677.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::io::Write;
use std::path::PathBuf;

use orcxide_core::{Bot, BotOffer, BotOffers, Template};

use crate::cli::usage;

pub fn run(
    caller: Option<&Bot>,
    chat: Option<PathBuf>,
    words: &[&str],
    out: &mut impl Write,
) -> Result<(), String> {
    let caller = caller.ok_or("Only a bot's chat proposes a new bot.")?;
    let mut offer = BotOffer {
        at: jiff::Timestamp::now().as_second(),
        chat,
        agent: caller.settings.agent.clone(),
        ..BotOffer::default()
    };
    let mut words = words.iter();
    while let Some(&flag) = words.next() {
        let value = (*words.next().ok_or_else(usage)?).to_owned();
        match flag {
            "--name" => offer.name = value,
            "--purpose" => offer.purpose = value,
            "--agent" => offer.agent = value,
            "--model" => offer.model = Some(value),
            "--template" => offer.template = Some(value),
            "--watches" => offer.watches = value,
            "--does" => offer.does = value,
            "--reports" => offer.reports = value,
            _ => return Err(usage()),
        }
    }
    if let Some(id) = &offer.template {
        let found = Template::with_id(id)
            .ok_or_else(|| format!("there is no template {id}: see `orcxide bot templates`"))?;
        for (text, of_template) in [
            (&mut offer.name, found.name),
            (&mut offer.purpose, found.line),
            (&mut offer.watches, found.watches),
            (&mut offer.does, found.does),
            (&mut offer.reports, found.reports),
        ] {
            if text.is_empty() {
                of_template.clone_into(text);
            }
        }
    }
    // What is typed to name it later is a plain name, as `bot create` wants it.
    let plain = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    offer.name = offer.name.trim().replace(' ', "-");
    let name = &offer.name;
    if name.is_empty() || name.starts_with('-') || !name.chars().all(plain) {
        return Err(format!("{name:?}: a name of letters, digits, - and _"));
    }
    let said = format!(
        "Proposed {name}: your owner sees a card. Nothing is made until they press Create bot."
    );
    BotOffers::new(&caller.home).add(offer)?;
    writeln!(out, "{said}").map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use orcxide_core::{BotOffers, BotSettings, Bots};

    use super::run;

    #[test]
    fn a_bot_proposes_one_and_nothing_is_made() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-offer-{}", std::process::id()));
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
            notifications: orcxide_core::BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        let bot = bots.create("scout", settings).expect("bot");
        let mut out = Vec::new();
        let words = ["--name", "Release notes", "--purpose", "Writes them."];
        assert!(run(None, None, &words, &mut out).is_err(), "not a bot");
        assert!(
            run(Some(&bot), None, &words[..2], &mut out).is_err(),
            "no purpose"
        );
        run(Some(&bot), None, &words, &mut out).expect("proposed");
        let offers = BotOffers::new(&bot.home).list().expect("read");
        assert_eq!(offers[0].name, "Release-notes");
        assert_eq!(offers[0].agent, "claude");
        assert_eq!(bots.list().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
