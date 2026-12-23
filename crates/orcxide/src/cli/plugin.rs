//! `orcxide plugin`: what is installed, what each would run, and the consent of the user.

use std::io::Write;

use super::usage;
use crate::plugins::{agree, directory, list};

pub fn run(words: &[String], out: &mut impl Write) -> Result<(), String> {
    let directory = directory().ok_or("there is no home directory")?;
    let (plugins, problems) = list(&directory);
    let said = |error: std::io::Error| error.to_string();
    let find = |name: &str| {
        let found = plugins.iter().find(|plugin| plugin.name == name);
        found.ok_or_else(|| format!("there is no plugin {name} in {}", directory.display()))
    };
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        ["list"] => {
            for plugin in &plugins {
                let state = if plugin.enabled {
                    "enabled"
                } else {
                    "not enabled"
                };
                let description = &plugin.manifest.description;
                writeln!(out, "{}\t{state}\t{description}", plugin.name).map_err(said)?;
            }
            problems
                .iter()
                .try_for_each(|problem| writeln!(out, "{problem}").map_err(said))
        }
        ["show", name] => out.write_all(find(name)?.text.as_bytes()).map_err(said),
        ["enable", name] => {
            let plugin = find(name)?;
            agree(&directory, name, Some(&plugin.text))?;
            writeln!(
                out,
                "enabled {name}, which may run what follows:\n{}",
                plugin.text
            )
            .map_err(said)
        }
        ["disable", name] => agree(&directory, name, None),
        _ => Err(usage()),
    }
}
