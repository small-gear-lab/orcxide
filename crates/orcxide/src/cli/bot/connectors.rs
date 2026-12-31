// The replies follow Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/shared/bots/connectors/bot-connector-offer.ts
//   src/shared/google/google-bot-connect-state.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `bot connectors --offer`: show the owner a card that connects a service to the bot of the chat.

use std::io::Write;

use orcxide_core::{Bots, CardKind};

use super::item::Caller;
use super::keep_card;
use crate::cli::usage;
use crate::google::Host;

/// What Orca connects through its cloud, of which orcxide has none.
const WITHOUT: [&str; 6] = ["slack", "linear", "webhook", "discord", "lark", "imessage"];
const NO_DIRECTIONS: &str = " Don't tell them where to click.";

pub fn run(bots: &Bots, from: &Caller, words: &[&str], out: &mut impl Write) -> Result<(), String> {
    let (service, workspace) = match *words {
        ["--offer", service] => (service, None),
        ["--offer", service, "--workspace", workspace] => (service, Some(workspace)),
        _ => return Err(usage()),
    };
    let (Some(bot), Some(_)) = (&from.bot, &from.chat) else {
        return Err("Run this from a bot's chat.".to_owned());
    };
    let (said, workspace) = match service {
        "github" => {
            let record = bots.github().get(&bot.folder)?;
            let scoped = workspace.map_or_default(|w| format!(" ({w})"));
            let said = if record.on && !record.repositories.is_empty() {
                format!(
                    "GitHub is already connected. Your owner now sees a card in this chat to add more GitHub \
                     repositories{scoped}; don't ask which."
                )
            } else {
                format!(
                    "Your owner now sees a Connect card for GitHub{scoped} in this chat; it turns to Connected \
                     once they connect it.{NO_DIRECTIONS}"
                )
            };
            (said, workspace.map(str::to_owned))
        }
        "google" => {
            let said = if Host::of_user()?.used_by(&bot.folder).is_some() {
                "Google is already on for you. Your owner now sees Google's Connected card in this chat.".to_owned()
            } else {
                format!(
                    "Your owner now sees a Connect card for Google in this chat; it turns to Connected once they \
                     connect it.{NO_DIRECTIONS}"
                )
            };
            (said, None)
        }
        "telegram" => {
            let said = format!(
                "Your owner now sees a Connect card for Telegram in this chat; it turns to Connected once they \
                 connect it.{NO_DIRECTIONS}"
            );
            (said, None)
        }
        other if WITHOUT.contains(&other) => {
            return Err(format!("orcxide has no {other} connector to offer."));
        }
        _ => return Err("--offer: github, google or telegram".to_owned()),
    };
    let card = CardKind::Connector {
        service: service.to_owned(),
        workspace,
    };
    keep_card(from.bot.as_ref(), from.chat.clone(), card);
    writeln!(out, "{said}").map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use orcxide_core::ChatCards;

    use super::*;

    #[test]
    fn a_service_is_offered_from_a_chat_of_a_bot() {
        let root = std::env::temp_dir().join(format!("orcxide-offered-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let bots = Bots::new(root.join("bots"));
        let bot = super::super::create(&bots, None, &root, "new", &[]).expect("made");
        let ask = |chat: Option<&str>, words: &[&str]| {
            let from = Caller {
                bot: Some(bot.clone()),
                chat: chat.map(Into::into),
                store: None,
                gh: Vec::new(),
                chats: None,
            };
            let mut out = Vec::new();
            run(&bots, &from, words, &mut out).map(|()| String::from_utf8_lossy(&out).into_owned())
        };
        assert!(ask(None, &["--offer", "github"]).is_err());
        assert!(ask(Some("chat"), &["--offer", "slack"]).is_err());
        let said = ask(Some("chat"), &["--offer", "github", "--workspace", "o/r"]).expect("shown");
        assert!(
            said.starts_with("Your owner now sees a Connect card for GitHub (o/r)"),
            "{said}"
        );
        let kept = ChatCards::new(&bot.home).list().expect("read");
        assert_eq!(kept.len(), 1);
        assert_eq!(
            kept[0].card,
            CardKind::Connector {
                service: "github".to_owned(),
                workspace: Some("o/r".to_owned()),
            }
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
