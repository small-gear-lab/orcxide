//! The repositories on SSH hosts that the configuration lists.

use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

use serde_json::json;

use super::usage;
use crate::backend::Change;
use crate::config::Config;
use crate::remotes::Reach;

/// A program of this machine, by its name.
fn installed(name: &str) -> Result<PathBuf, String> {
    let search = std::env::var_os("PATH").unwrap_or_default();
    orcxide_core::find_command(name, &search).ok_or_else(|| format!("{name} is not installed"))
}

fn mounts() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("HOME is not set")?;
    Ok(home.join("orcxide/remotes"))
}

pub fn run(words: &[String], as_json: bool, out: &mut impl Write) -> Result<(), String> {
    let Config {
        remotes,
        ssh_hosts: targets,
        ..
    } = Config::load()?;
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
            let ssh = installed("ssh")?;
            let of_host: Vec<_> = remotes.iter().filter(|r| r.host == host).collect();
            if of_host.is_empty() {
                return Err(format!("there is no remote on {host} in the configuration"));
            }
            for remote in of_host {
                let reach = Reach::of(&remote.host, &targets);
                for (path, branch) in remote.worktrees(&reach, &ssh)? {
                    writeln!(out, "{path}\t{}", branch.unwrap_or_default()).map_err(said)?;
                }
            }
            Ok(())
        }
        [act @ ("mount" | "unmount"), host] => {
            let of_host: Vec<_> = remotes.iter().filter(|r| r.host == host).collect();
            if of_host.is_empty() {
                return Err(format!("there is no remote on {host} in the configuration"));
            }
            let repositories = super::repositories()?;
            let root = mounts()?;
            for remote in of_host {
                let point = if act == "mount" {
                    let reach = Reach::of(&remote.host, &targets);
                    let point = remote.mount(&reach, &installed("sshfs")?, &root)?;
                    repositories.change(Change::Add(point.clone()))?;
                    point
                } else {
                    let point = remote.mount_point(&root);
                    // Off the list first: a mount that is in use stays, and can be tried again.
                    drop(repositories.change(Change::Forget(point.clone())));
                    let done = Command::new(installed("fusermount3")?)
                        .arg("-u")
                        .arg(&point)
                        .status()
                        .map_err(|error| error.to_string())?;
                    if !done.success() {
                        return Err(format!("{} could not be unmounted", point.display()));
                    }
                    point
                };
                writeln!(out, "{}", point.display()).map_err(said)?;
            }
            Ok(())
        }
        _ => Err(usage()),
    }
}
