//! `orcxide browser`: an agent drives the Chromium of orcxide: open a page, list what is on it, press and fill what
//! was listed, take a picture.

use std::fs;
use std::io::Write;
use std::path::Path;

use serde_json::json;

use super::usage;
use crate::browser::{SNAPSHOT, Session, profile_directory, session};
use crate::config::Config;

pub fn run(here: &Path, words: &[String], out: &mut impl Write) -> Result<(), String> {
    let config = Config::load()?.browser;
    let profile = profile_directory(config.profile.as_deref())?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let said = |error: std::io::Error| error.to_string();
    if let ["open", url] = words[..] {
        // A file of the directory the command is given in may be named without a scheme.
        let file = here.join(url);
        let url = if file.is_file() {
            format!("file://{}", file.display())
        } else {
            url.to_owned()
        };
        return session(&profile, config.program.as_deref())?.navigate(&url);
    }
    let mut session = Session::connect(&profile)?;
    if words == ["stop"] {
        return session.call("Browser.close", &json!({})).map(drop);
    }
    session.attach()?;
    match words[..] {
        ["snapshot"] => {
            let listed = session.evaluate(SNAPSHOT)?;
            writeln!(out, "{}", listed.as_str().unwrap_or_default()).map_err(said)
        }
        ["click", reference] => {
            session.on_element(reference, "e.click()")?;
            session.wait_for_the_page()
        }
        ["fill", reference, text] => {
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
