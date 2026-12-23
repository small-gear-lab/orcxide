//! The repositories on SSH hosts that the configuration lists.

use std::io::Write;

use serde_json::json;

use super::usage;
use crate::config::Config;

pub fn run(words: &[String], as_json: bool, out: &mut impl Write) -> Result<(), String> {
    let remotes = Config::load()?.remotes;
    let said = |error: std::io::Error| error.to_string();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        ["list"] => {
            if as_json {
                let list: Vec<_> = remotes
                    .iter()
                    .map(|r| json!({"host": r.host, "repository": r.repository, "forward": r.forward}))
                    .collect();
                return writeln!(out, "{}", json!(list)).map_err(said);
            }
            remotes
                .iter()
                .try_for_each(|r| writeln!(out, "{}\t{}", r.host, r.repository.display()))
                .map_err(said)
        }
        ["worktrees", host] => {
            let search = std::env::var_os("PATH").unwrap_or_default();
            let ssh = orcxide_core::find_command("ssh", &search).ok_or("ssh is not installed")?;
            let of_host: Vec<_> = remotes.iter().filter(|r| r.host == host).collect();
            if of_host.is_empty() {
                return Err(format!("there is no remote on {host} in the configuration"));
            }
            for remote in of_host {
                for (path, branch) in remote.worktrees(&ssh)? {
                    writeln!(out, "{path}\t{}", branch.unwrap_or_default()).map_err(said)?;
                }
            }
            Ok(())
        }
        _ => Err(usage()),
    }
}
