//! `orcxide plugin`: what is installed, what each would run, the consent of the user, and the catalogs they come
//! from.
//!
//! The commands with flags, their codes and what they say follow Orca (<https://github.com/stablyai/orca>) at commit
//! 9e2ada721b08: `src/cli/specs/plugin.ts`, `src/cli/specs/plugin-install.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

mod authoring;

use std::io::Write;

use serde_json::{Value, json};

use super::orca::{Call, Failure, Reply, SPEC, Spec, confirmed, set_exit_code};
use super::usage;
use crate::marketplace::{Entry, Market, Source, Staged, Store};
use crate::plugins::{Action, Manifest, agree, directory, list};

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

/// The codes of Orca: 2 for a plugin that is not valid, 3 for one that waits for approval.
const INVALID: u8 = 2;
const APPROVAL: u8 = 3;

pub const SPECS: &[Spec] = &[
    Spec {
        path: "plugin create",
        summary: "Scaffold a new orcxide plugin from a template",
        usage: "plugin create <dir> --template <theme|icon-theme|command|panel|mcp-server> [--name <display name>] [--json]",
        flags: "dir template name",
        positional: &["dir"],
        notes: &[
            "Writes into a new or empty folder (a .git folder is allowed) and never overwrites; it runs no Git, package install or plugin code.",
            "theme and icon-theme are content only: enabling them runs nothing.",
        ],
        examples: &["orcxide plugin create ./status --template panel"],
        run: authoring::create,
        ..SPEC
    },
    Spec {
        path: "plugin release-entry",
        summary: "Print the catalog release entry for a plugin folder's committed HEAD",
        usage: "plugin release-entry <dir> [--json]",
        flags: "dir",
        positional: &["dir"],
        notes: &["The folder must hold no change that is not committed. Nothing is published."],
        run: authoring::release_entry,
        ..SPEC
    },
    Spec {
        path: "plugin install",
        summary: "Install a plugin from a catalog; one that runs commands needs --approve",
        usage: "plugin install <publisher.id> [--catalog <name|url>] [--approve <fingerprint>] [--json]",
        flags: "source catalog approve",
        positional: &["source"],
        notes: &[
            "Plugins of themes and icons only install without approval. One with commands or panels fails with approval_required before anything is written; it prints what the plugin would run and the command to repeat with --approve <fingerprint>, which is bound to that commit and plugin.toml.",
            "Exit codes: 0 ok, 1 error, 3 approval is needed (approval_required or approval_stale).",
        ],
        examples: &["orcxide plugin install acme.dusk-theme"],
        run: |call| install(&market()?, call),
        ..SPEC
    },
    Spec {
        path: "plugin update",
        summary: "Update one installed plugin, or all of them",
        usage: "plugin update <plugin-key|--all> [--approve <fingerprint>] [--json]",
        flags: "plugin all approve",
        switches: "all",
        positional: &["plugin"],
        notes: &[
            "A new version of a plugin with commands or panels needs --approve, as in the window.",
            "Exit codes: 0 ok, 1 error, 3 approval is needed.",
        ],
        run: |call| update(&market()?, call),
        ..SPEC
    },
    Spec {
        path: "plugin uninstall",
        summary: "Remove a plugin that was installed from a catalog",
        usage: "plugin uninstall <plugin-key> --force [--json]",
        flags: "plugin force",
        switches: "force",
        positional: &["plugin"],
        notes: &["Deletes its files and the consent to it."],
        run: |call| uninstall(&market()?, call),
        ..SPEC
    },
    Spec {
        path: "plugin catalog list",
        summary: "List the plugin catalogs",
        usage: "plugin catalog list [--json]",
        run: |_| catalogs(&market()?),
        ..SPEC
    },
    Spec {
        path: "plugin catalog add",
        summary: "Add a plugin catalog; needs --approve",
        usage: "plugin catalog add <owner/repo|git-url> [--ref <branch>] [--approve <fingerprint>] [--json]",
        flags: "source ref approve",
        positional: &["source"],
        notes: &[
            "A catalog decides which repositories plugins are installed from, so adding one fails with approval_required until repeated with --approve <fingerprint> for that URL and branch. Adding one that is there only reads it again.",
            "--ref defaults to main.",
        ],
        run: |call| add_catalog(&market()?, call),
        ..SPEC
    },
    Spec {
        path: "plugin catalog rm",
        aliases: &["plugin catalog remove"],
        summary: "Remove a plugin catalog",
        usage: "plugin catalog rm <name|url> --force [--json]",
        flags: "catalog force",
        switches: "force",
        positional: &["catalog"],
        notes: &["Plugins installed from it stay installed but no longer update."],
        run: |call| remove_catalog(&market()?, call),
        ..SPEC
    },
    Spec {
        path: "plugin validate",
        aliases: &["plugin check"],
        summary: "Check a plugin folder the way orcxide will read it",
        usage: "plugin validate <dir> [--json]",
        flags: "path",
        positional: &["path"],
        notes: &[
            "Runs nothing of the plugin. Exit codes: 0 ok, 2 the plugin is invalid (plugin_invalid).",
        ],
        run: |call| inspect(call, false),
        ..SPEC
    },
    Spec {
        path: "plugin inspect",
        summary: "Show what a plugin folder brings and what it would run",
        usage: "plugin inspect <dir> [--json]",
        flags: "path",
        positional: &["path"],
        run: |call| inspect(call, true),
        ..SPEC
    },
];

fn market() -> Result<Market, Failure> {
    let plugins = directory().ok_or_else(|| Failure::runtime("there is no home directory"))?;
    let config = plugins
        .parent()
        .ok_or_else(|| Failure::runtime("there is no configuration directory"))?;
    Ok(Market::new(config.to_owned()))
}

/// What an approval is bound to.
fn fingerprint(kind: &str, parts: &[&str]) -> String {
    let hash = parts
        .iter()
        .flat_map(|part| part.bytes().chain([0]))
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("{kind}-{hash:016x}")
}

/// Whether `--approve` names what is asked for; else what is asked, and how to say yes.
fn approved(call: &Call, wanted: &str, what: &str, command: &str) -> Result<(), Failure> {
    let given = call.optional("approve");
    if given == Some(wanted) {
        return Ok(());
    }
    set_exit_code(APPROVAL);
    let code = if given.is_some() {
        "approval_stale"
    } else {
        "approval_required"
    };
    Err(Failure::new(
        code,
        format!("Nothing was done. This needs approval:\n{what}"),
    )
    .next(format!("Run `{command} --approve {wanted}`.")))
}

/// Themes, icons and templates of new files run nothing.
const fn runs_nothing(manifest: &Manifest) -> bool {
    manifest.commands.is_empty() && manifest.panels.is_empty() && manifest.mcp_servers.is_empty()
}

fn entry_of<'a>(
    store: &'a Store,
    id: &str,
    catalog: Option<&str>,
) -> Result<(&'a str, &'a Entry), Failure> {
    let mut found = store
        .catalogs
        .iter()
        .filter(|c| catalog.is_none_or(|wanted| c.index.name == wanted || c.source.url == wanted))
        .flat_map(|c| {
            let entries = c.index.plugins.iter().filter(|entry| entry.id == id);
            entries.map(move |entry| (c.source.url.as_str(), entry))
        });
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one),
        (Some(_), Some(_)) => Err(Failure::argument(format!(
            "More than one catalog lists {id}; choose one with --catalog."
        ))),
        (None, _) => Err(
            Failure::new("plugin_not_found", format!("No catalog lists {id}."))
                .next("Run `orcxide plugin catalog list`."),
        ),
    }
}

/// Put `staged` in place, once approved if it runs commands.
fn put(market: &Market, call: &Call, staged: &Staged, command: &str) -> Result<(), Failure> {
    if !runs_nothing(&staged.manifest) && market.wants_consent(staged) {
        let wanted = fingerprint("ap1", &[&staged.id, &staged.commit, &staged.text]);
        let what = format!(
            "{} from {} at {}:\n{}",
            staged.id, staged.source.url, staged.commit, staged.text
        );
        approved(call, &wanted, &what, command)?;
    }
    market.install(staged).map_err(Failure::runtime)
}

fn install(market: &Market, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("source")?;
    let store = market.load().map_err(Failure::runtime)?;
    let (catalog, entry) = entry_of(&store, id, call.optional("catalog"))?;
    let staged = market.stage(catalog, entry).map_err(Failure::runtime)?;
    put(
        market,
        call,
        &staged,
        &format!("orcxide plugin install {id}"),
    )?;
    Ok(Reply {
        result: json!({"installed": {"plugin": id, "commit": staged.commit, "catalog": catalog}}),
        text: format!("Installed {id} at {}.", staged.commit),
    })
}

/// Whether there was a newer version, which is now installed.
fn update_one(market: &Market, call: &Call, id: &str) -> Result<bool, Failure> {
    let store = market.load().map_err(Failure::runtime)?;
    let installed = store.installed.get(id).ok_or_else(|| {
        Failure::new(
            "plugin_not_found",
            format!("{id} was not installed from a catalog."),
        )
    })?;
    let catalog = store
        .catalogs
        .iter()
        .find(|c| c.source.url == installed.catalog)
        .ok_or_else(|| {
            Failure::runtime(format!(
                "The catalog of {id} was removed, so it is not updated."
            ))
        })?;
    market.refresh(&catalog.source).map_err(Failure::runtime)?;
    let store = market.load().map_err(Failure::runtime)?;
    let (catalog, entry) = entry_of(&store, id, Some(&installed.catalog))?;
    let staged = market.stage(catalog, entry).map_err(Failure::runtime)?;
    if staged.commit == installed.commit {
        return Ok(false);
    }
    put(
        market,
        call,
        &staged,
        &format!("orcxide plugin update {id}"),
    )?;
    Ok(true)
}

fn update(market: &Market, call: &Call) -> Result<Reply, Failure> {
    let one = call.optional("plugin");
    if call.has("all") == one.is_some() {
        return Err(Failure::argument("Name a plugin, or pass --all."));
    }
    if call.has("all") && call.has("approve") {
        return Err(Failure::argument("--approve is for one plugin."));
    }
    let store = market.load().map_err(Failure::runtime)?;
    let ids: Vec<String> = one.map_or_else(
        || store.installed.keys().cloned().collect(),
        |id| vec![id.to_owned()],
    );
    let (mut updated, mut current, mut failed) = (Vec::new(), Vec::new(), Vec::new());
    for id in ids {
        match update_one(market, call, &id) {
            Ok(true) => updated.push(id),
            Ok(false) => current.push(id),
            Err(failure) if one.is_some() => return Err(failure),
            Err(failure) => failed.push((id, failure)),
        }
    }
    if !failed.is_empty() {
        let said: Vec<String> = failed
            .iter()
            .map(|(id, failure)| format!("{id}: {} {}", failure.message, failure.next.join(" ")))
            .collect();
        let waits = failed.iter().any(|(_, f)| f.code.starts_with("approval_"));
        let code = if waits {
            "approval_required"
        } else {
            "update_failed"
        };
        if waits {
            set_exit_code(APPROVAL);
        }
        return Err(Failure::new(
            code,
            format!("Updated: {}.\n{}", updated.join(", "), said.join("\n")),
        ));
    }
    let lines: Vec<String> = updated
        .iter()
        .map(|id| format!("Updated {id}."))
        .chain(current.iter().map(|id| format!("{id} is up to date.")))
        .collect();
    Ok(Reply {
        result: json!({"updated": updated, "current": current}),
        text: if lines.is_empty() {
            "No plugins are installed from a catalog.".to_owned()
        } else {
            lines.join("\n")
        },
    })
}

fn uninstall(market: &Market, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("plugin")?;
    let store = market.load().map_err(Failure::runtime)?;
    if !store.installed.contains_key(id) {
        return Err(Failure::new(
            "plugin_not_found",
            format!("{id} was not installed from a catalog."),
        ));
    }
    confirmed(
        call,
        &format!("the files of the plugin {id} and the consent to it"),
    )?;
    market.remove(id).map_err(Failure::runtime)?;
    Ok(Reply {
        result: json!({"uninstalled": id}),
        text: format!("Uninstalled {id}."),
    })
}

fn catalogs(market: &Market) -> Result<Reply, Failure> {
    let store = market.load().map_err(Failure::runtime)?;
    let rows: Vec<Value> = store
        .catalogs
        .iter()
        .map(|c| {
            json!({"name": c.index.name, "url": c.source.url, "ref": c.source.git_ref,
                "commit": c.commit, "plugins": c.index.plugins.iter().map(|p| &p.id).collect::<Vec<_>>()})
        })
        .collect();
    let text = if store.catalogs.is_empty() {
        "No plugin catalogs.".to_owned()
    } else {
        store
            .catalogs
            .iter()
            .map(|c| {
                let count = c.index.plugins.len();
                format!(
                    "{}  {}  {}  {count} plugins",
                    c.index.name, c.source.url, c.source.git_ref
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    Ok(Reply {
        result: json!({"catalogs": rows}),
        text,
    })
}

fn add_catalog(market: &Market, call: &Call) -> Result<Reply, Failure> {
    let given = call.required("source")?;
    // `owner/repo` is a repository of GitHub.
    let short = given.split('/').count() == 2 && !given.contains(':');
    let url = if short {
        format!("https://github.com/{given}.git")
    } else {
        given.to_owned()
    };
    let git_ref = call.optional("ref").unwrap_or("main").to_owned();
    let store = market.load().map_err(Failure::runtime)?;
    let source = Source { url, git_ref };
    if !store.catalogs.iter().any(|c| c.source == source) {
        let wanted = fingerprint("cat1", &[&source.url, &source.git_ref]);
        let what = format!("the catalog {} at {}", source.url, source.git_ref);
        let command = format!(
            "orcxide plugin catalog add {given} --ref {}",
            source.git_ref
        );
        approved(call, &wanted, &what, &command)?;
    }
    market.refresh(&source).map_err(Failure::runtime)?;
    Ok(Reply {
        result: json!({"added": {"url": source.url, "ref": source.git_ref}}),
        text: format!("Read the catalog {}.", source.url),
    })
}

fn remove_catalog(market: &Market, call: &Call) -> Result<Reply, Failure> {
    let wanted = call.required("catalog")?;
    let store = market.load().map_err(Failure::runtime)?;
    let found: Vec<&Source> = store
        .catalogs
        .iter()
        .filter(|c| c.index.name == wanted || c.source.url == wanted)
        .map(|c| &c.source)
        .collect();
    let [source] = found[..] else {
        return Err(Failure::argument(if found.is_empty() {
            format!("There is no catalog {wanted}.")
        } else {
            format!("More than one catalog is called {wanted}; name it by its URL.")
        }));
    };
    confirmed(call, &format!("the catalog {} from the list", source.url))?;
    market.remove_catalog(source).map_err(Failure::runtime)?;
    Ok(Reply {
        result: json!({"removed": source.url}),
        text: format!("Removed the catalog {}.", source.url),
    })
}

fn inspect(call: &Call, all: bool) -> Result<Reply, Failure> {
    let folder = call.here.join(call.required("path")?);
    let invalid = |why: String| {
        set_exit_code(INVALID);
        Failure::new("plugin_invalid", why)
    };
    let (manifest, text) = authoring::checked(&folder).map_err(invalid)?;
    let actions = |actions: &[Action]| -> Vec<Value> {
        actions
            .iter()
            .map(|action| json!({"title": action.title, "run": action.run}))
            .collect()
    };
    let approval = !runs_nothing(&manifest);
    let mut result = json!({"valid": true, "needsApproval": approval});
    let mut lines = vec![format!(
        "Valid. It {} approval.",
        if approval { "needs" } else { "needs no" }
    )];
    if all {
        result["description"] = json!(manifest.description);
        result["commands"] = json!(actions(&manifest.commands));
        result["panels"] = json!(actions(&manifest.panels));
        result["mcpServers"] = json!(
            (manifest.mcp_servers.iter())
                .map(
                    |s| json!({"name": s.name, "url": s.url, "command": s.command, "args": s.args})
                )
                .collect::<Vec<_>>()
        );
        result["themes"] = json!(manifest.themes.iter().map(|t| &t.name).collect::<Vec<_>>());
        result["fingerprint"] = json!(fingerprint("ap1", &[&text]));
        lines.push(text);
    }
    Ok(Reply {
        result,
        text: lines.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::orca::test_call;
    use crate::marketplace::tests::catalog;

    #[test]
    fn a_plugin_is_installed_once_approved_and_removed_only_with_force() {
        let root = std::env::temp_dir().join(format!("orcxide-plugin-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = catalog(&root);
        let market = Market::new(root.join("config"));
        let call = |command: &str, words: &[&str]| test_call(command, &root, words);
        let approval = |failure: Failure| {
            let next = failure.next.join(" ");
            let at = next.find("--approve ").expect("fingerprint") + "--approve ".len();
            (failure.code, next[at..].trim_end_matches("`.").to_owned())
        };

        let words = [source.url.as_str()];
        let refused = add_catalog(&market, &call("plugin catalog add", &words))
            .err()
            .expect("asks");
        let (code, yes) = approval(refused);
        assert_eq!(code, "approval_required");
        assert_eq!(market.load().expect("load").catalogs.len(), 0);
        let words = [source.url.as_str(), "--approve", &yes];
        add_catalog(&market, &call("plugin catalog add", &words)).expect("added");
        assert!(catalogs(&market).expect("list").text.contains("1 plugins"));

        let refused = install(&market, &call("plugin install", &["t.say"]))
            .err()
            .expect("asks");
        assert!(refused.message.contains("echo one"), "{}", refused.message);
        let (_, yes) = approval(refused);
        assert!(!market.plugins().join("t.say").exists());
        let stale = ["t.say", "--approve", "ap1-0"];
        let refused = install(&market, &call("plugin install", &stale))
            .err()
            .expect("stale");
        assert_eq!(refused.code, "approval_stale");
        let words = ["t.say", "--approve", &yes];
        install(&market, &call("plugin install", &words)).expect("installed");
        assert!(market.plugins().join("t.say/plugin.toml").is_file());
        let current = update(&market, &call("plugin update", &["--all"])).expect("update");
        assert_eq!(current.result["current"][0], "t.say");

        let refused = uninstall(&market, &call("plugin uninstall", &["t.say"]))
            .err()
            .expect("asks");
        assert_eq!(refused.code, "confirmation_required");
        assert!(market.plugins().join("t.say").is_dir());
        uninstall(&market, &call("plugin uninstall", &["t.say", "--force"])).expect("removed");
        assert!(!market.plugins().join("t.say").exists());

        let url = source.url.as_str();
        assert!(remove_catalog(&market, &call("plugin catalog rm", &[url])).is_err());
        let words = [url, "--force"];
        remove_catalog(&market, &call("plugin catalog rm", &words)).expect("removed");
        assert_eq!(market.load().expect("load").catalogs.len(), 0);

        inspect(&call("plugin validate", &["plugin"]), false).expect("valid");
        let broken = inspect(&call("plugin validate", &["."]), false)
            .err()
            .expect("no plugin.toml");
        assert_eq!(broken.code, "plugin_invalid");
        set_exit_code(0);
        let _ = std::fs::remove_dir_all(&root);
    }
}
