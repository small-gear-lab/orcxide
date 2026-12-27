//! `orcxide browser`: an agent drives the Chromium of orcxide: open a page, list what is on it, press and fill what
//! was listed, take a picture.

use std::fs;
use std::io::Write;
use std::path::Path;

use serde_json::json;

use super::{orca, usage};
use crate::browser::address::address;
use crate::browser::kagi;
use crate::browser::owner;
use crate::browser::view;
use crate::browser::{SNAPSHOT, Session, profile_directory, session};
use crate::config::Config;

/// Speak to the tab of the workspace that the command is given in.
fn in_workspace(here: &Path, session: &mut Session) -> Result<(), String> {
    session.in_workspace(orca::workspace_key(here)?);
    session.attach()
}

pub fn run(here: &Path, words: &[String], out: &mut impl Write) -> Result<(), String> {
    let config = Config::load()?.browser;
    let profile = profile_directory(config.profile.as_deref(), config.program.as_deref())?;
    owner::held_by_command_line(&profile)?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let said = |error: std::io::Error| error.to_string();
    // The last word, where it confirms that something is lost.
    let (force, words) = match words[..] {
        ["open" | "stop", .., "--force"] | ["fill", _, _, "--force"] => {
            (true, &words[..words.len() - 1])
        }
        _ => (false, &words[..]),
    };
    crate::browser::mark_driven(&profile);
    if let ["open", url] = words {
        // A file of the directory the command is given in may be named without a scheme.
        let file = here.join(url);
        let url = if file.is_file() {
            format!("file://{}", file.display())
        } else {
            address(url)
        };
        let mut session = session(&profile, config.program.as_deref())?;
        in_workspace(here, &mut session)?;
        orca::older::leave_page(here, force, &mut session)?;
        return session.navigate(&url);
    }
    let mut session = Session::connect(&profile)?;
    if words == ["stop"] {
        orca::older::stop_browser(here, force, &mut session)?;
        return session.call("Browser.close", &json!({})).map(drop);
    }
    in_workspace(here, &mut session)?;
    view::apply(&mut session, &profile)?;
    match *words {
        ["snapshot"] => {
            let listed = session.evaluate(SNAPSHOT)?;
            let listed = kagi::redacted_snapshot(listed.as_str().unwrap_or_default());
            writeln!(out, "{listed}").map_err(said)
        }
        ["click", reference] => {
            session.on_element(reference, "e.click()")?;
            session.wait_for_the_page()
        }
        ["fill", reference, text] => {
            // One that is no number is refused by what follows.
            if let Ok(number) = reference.trim_matches(['[', ']']).parse() {
                orca::older::fill(here, force, &mut session, number, text)?;
            }
            session.on_element(reference, "e.focus(); if (e.select) e.select()")?;
            session.call("Input.insertText", &json!({ "text": text }))?;
            session.on_element(
                reference,
                "e.dispatchEvent(new Event('change', {bubbles: true}))",
            )
        }
        ["screenshot", file] => fs::write(here.join(file), session.picture()?).map_err(said),
        _ => Err(usage()),
    }
}
