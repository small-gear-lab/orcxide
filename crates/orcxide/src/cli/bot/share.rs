//! `orcxide bot share` and `orcxide bot import`: a copy of a bot as a file.

use std::io::Write;
use std::path::Path;

use orcxide_core::{Bot, BotSettings, Bots};

use crate::automations::Store;
use crate::bot_package::{self, flag_label};
use crate::cli::usage;

/// Write the copy of `bot` that the options ask for.
pub fn share(
    bot: &Bot,
    automations: &Store,
    here: &Path,
    options: &[&str],
    out: &mut impl Write,
) -> Result<(), String> {
    let (mut to, mut note, mut memory, mut force) = (None, "", false, false);
    let mut options = options.iter();
    while let Some(&option) = options.next() {
        match option {
            "--memory" => memory = true,
            "--force" => force = true,
            "--out" => to = Some(here.join(options.next().ok_or_else(usage)?)),
            "--note" => note = options.next().ok_or_else(usage)?,
            _ => return Err(usage()),
        }
    }
    let to = to.ok_or_else(usage)?;
    let (package, left_out) = bot_package::pack(bot, &automations.automations()?, memory, note)?;
    if !force && to.symlink_metadata().is_ok() {
        return Err(format!(
            "{} is there already; --force replaces what is in it",
            to.display()
        ));
    }
    bot_package::write(&to, &package, force)?;
    let failed = |error: std::io::Error| error.to_string();
    for (what, why) in left_out {
        writeln!(out, "left out\t{what}\t{why}").map_err(failed)?;
    }
    for (flag, at, line) in package.flags() {
        writeln!(out, "warning\t{}\t{at}:{line}", flag_label(flag)).map_err(failed)?;
    }
    writeln!(out, "{}", to.display()).map_err(failed)
}

/// Make a bot from the copy in `file`. It has the permission of the settings, and its automations are off.
pub fn import(
    bots: &Bots,
    automations: &Store,
    here: &Path,
    file: &str,
    options: &[&str],
    out: &mut impl Write,
) -> Result<(), String> {
    let package = bot_package::read(&here.join(file))?;
    let agent = match *options {
        [] => package.agent_hint.clone(),
        ["--agent", agent] => agent.to_owned(),
        _ => return Err(usage()),
    };
    let settings = BotSettings {
        agent,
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
    let failed = |error: std::io::Error| error.to_string();
    for (flag, at, line) in package.flags() {
        writeln!(out, "warning\t{}\t{at}:{line}", flag_label(flag)).map_err(failed)?;
    }
    let bot = bot_package::unpack(bots, Some(automations), &package, settings)?;
    for tool in &package.tools {
        for variable in &tool.variables {
            writeln!(out, "not set\t{}\t{variable}", tool.name).map_err(failed)?;
        }
    }
    writeln!(out, "{}", bot.home.display()).map_err(failed)
}
