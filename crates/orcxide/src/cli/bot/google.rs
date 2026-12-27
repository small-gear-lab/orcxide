//! `orcxide bot google`: sign a bot in to read its owner's Gmail and Calendar, with an OAuth client of the owner.

use std::fs;
use std::io::Write;

use orcxide_core::Bots;

use crate::google::Google;

/// `words` follow `bot google`.
pub fn run(bots: &Bots, words: &[&str], out: &mut impl Write) -> Result<(), String> {
    const USAGE: &str = "bot google status --bot X | connect --bot X --client <file of a Desktop app client> | \
         disconnect --bot X --force";
    let (verb, mut rest) = words.split_first().ok_or(USAGE)?;
    let (mut bot, mut client, mut force) = (None, None, false);
    while let Some((&word, after)) = rest.split_first() {
        rest = after;
        let mut value = || {
            let (&value, after) = rest.split_first().ok_or(USAGE)?;
            rest = after;
            Ok::<_, String>(value)
        };
        match word {
            "--bot" => bot = Some(value()?),
            "--client" => client = Some(value()?),
            "--force" => force = true,
            _ => return Err(USAGE.to_owned()),
        }
    }
    let bot = bot.ok_or("Name the bot with --bot.")?;
    let bot = bots.find(bot).map_err(|error| error.to_string())?;
    let google = Google::of_user(&bot.home);
    let failed = |error: std::io::Error| error.to_string();
    let account = google.account();
    match *verb {
        "status" => {
            let said = account.unwrap_or_else(|| "not signed in".to_owned());
            writeln!(out, "{said}").map_err(failed)
        }
        "connect" => {
            if let Some(account) = account.filter(|_| !force) {
                return Err(format!(
                    "nothing was done. This would be lost: the sign-in to {account}. Pass --force to do it anyway."
                ));
            }
            let client = client.ok_or(USAGE)?;
            let client =
                fs::read_to_string(client).map_err(|error| format!("{client}: {error}"))?;
            let attempt = google.begin(&client)?;
            writeln!(out, "Open this page:\n{}", attempt.authorization).map_err(failed)?;
            out.flush().map_err(failed)?;
            let account = attempt.wait()?;
            writeln!(out, "Signed in to {account}.").map_err(failed)
        }
        "disconnect" => {
            let Some(account) = account else {
                return Ok(());
            };
            if !force {
                return Err(format!(
                    "nothing was done. This would be lost: the sign-in to {account}. Pass --force to do it anyway."
                ));
            }
            google.disconnect()
        }
        _ => Err(USAGE.to_owned()),
    }
}
