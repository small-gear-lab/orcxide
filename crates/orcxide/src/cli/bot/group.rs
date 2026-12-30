//! `orcxide bot group`: the group chats as a member sees them, and its way to reply.

use std::io::{Read as _, Write};
use std::path::Path;

use orcxide_core::{Bot, Bots};
use serde_json::json;

use super::super::usage;

/// `words` follow `bot group`; `caller` is the bot that runs this.
pub fn run(
    bots: &Bots,
    caller: Option<&Bot>,
    here: &Path,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let failed = |error: std::io::Error| error.to_string();
    let groups = bots.groups();
    let find = |id: &str| {
        let id: u64 = id.parse().map_err(|_| usage())?;
        let all = groups.list().map_err(failed)?;
        let found = all.into_iter().find(|group| group.id == id);
        found.ok_or_else(|| format!("there is no group {id}"))
    };
    match words {
        ["list"] => {
            let all = groups.list().map_err(failed)?;
            let shown: Vec<_> = all
                .iter()
                .filter(|g| caller.is_none_or(|bot| g.member(&bot.folder).is_some()))
                .collect();
            if as_json {
                return writeln!(out, "{}", json!(shown)).map_err(failed);
            }
            shown
                .iter()
                .try_for_each(|g| writeln!(out, "{}\t{}", g.id, g.name))
                .map_err(failed)
        }
        ["show", id, room @ ..] => {
            let thread = match room {
                [] => None,
                ["--thread", thread] => Some(thread.parse().map_err(|_| usage())?),
                _ => return Err(usage()),
            };
            let group = find(id)?;
            if caller.is_some_and(|bot| group.member(&bot.folder).is_none()) {
                return Err(format!("this bot is not a member of group {id}"));
            }
            if as_json {
                let said: Vec<_> = group.said_in(thread).collect();
                return writeln!(out, "{}", json!(said)).map_err(failed);
            }
            group
                .said_in(thread)
                .try_for_each(|m| writeln!(out, "{}: {}", m.name, m.text))
                .map_err(failed)
        }
        ["reply", id, options @ ..] => {
            let (thread, option, value) = match options {
                [option, value] => (None, option, value),
                ["--thread", thread, option, value] => {
                    (Some(thread.parse().map_err(|_| usage())?), option, value)
                }
                _ => return Err(usage()),
            };
            let bot = caller.ok_or("Only a chat of a bot replies to its group.")?;
            let text = match *option {
                "--body" => (*value).to_owned(),
                "--body-file" => read(here, value)?,
                _ => return Err(usage()),
            };
            let group = find(id)?;
            let now = jiff::Timestamp::now().as_second();
            groups.reply(group.id, thread, bot, &text, &bots.list(), now)?;
            writeln!(out, "Posted to {}.", group.name).map_err(failed)
        }
        _ => Err(usage()),
    }
}

/// The text of a file, or of standard input for `-`.
pub(super) fn read(here: &Path, file: &str) -> Result<String, String> {
    let mut text = String::new();
    let failed = |error: std::io::Error| format!("{file}: {error}");
    if file == "-" {
        std::io::stdin()
            .take(100_000)
            .read_to_string(&mut text)
            .map_err(failed)?;
    } else {
        std::fs::File::open(here.join(file))
            .and_then(|opened| opened.take(100_000).read_to_string(&mut text))
            .map_err(failed)?;
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use orcxide_core::{BotNotifications, BotSettings, ReplyMode};

    #[test]
    fn a_member_replies_and_a_stranger_cannot() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-group-{}", std::process::id()));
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
            notifications: BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        let made = ["Sage", "Scout", "Other"]
            .map(|name| bots.create(name, settings.clone()).expect("made"));
        let members = ["sage".to_owned(), "scout".to_owned()];
        bots.groups()
            .create("Duo", &members, ReplyMode::All)
            .expect("made");
        let ask = |caller: &Bot, words: &[&str]| {
            let mut out = Vec::new();
            run(&bots, Some(caller), Path::new("/"), words, false, &mut out)
                .map(|()| String::from_utf8(out).expect("text"))
        };
        assert!(ask(&made[2], &["reply", "1", "--body", "hi"]).is_err());
        assert!(ask(&made[2], &["show", "1"]).is_err());
        ask(&made[0], &["reply", "1", "--body", "done"]).expect("posted");
        assert_eq!(ask(&made[1], &["show", "1"]).expect("read"), "Sage: done\n");
        assert_eq!(ask(&made[2], &["list"]).expect("none"), "");
        assert_eq!(ask(&made[1], &["list"]).expect("one"), "1\tDuo\n");
        let _ = std::fs::remove_dir_all(root);
    }
}
