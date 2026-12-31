//! The accounts of the configuration: signing in to add one, listing and removing them. The rest of the file,
//! comments too, stays.
//!
//! `account add`, `list` and `rm`, their flags and what they say follow Orca (<https://github.com/stablyai/orca>) at
//! commit 9e2ada721b08: `src/cli/accounts/account.ts`, `src/cli/accounts/account-list-format.ts`,
//! `src/cli/specs/account.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use super::orca::{Call, Failure, Reply, SPEC, Spec, confirmed};
use crate::account_kinds;
use crate::account_sharing::{Sharing, SystemHomes};
use crate::config::{Account, AgentsConfig, Config};
use crate::i18n::tr;

/// The e-mail address of the sign-in that `text` is of, with the organization when it has one.
pub fn identity(agent: &str, text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    let said = |value: &Value| {
        let text = value.as_str()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    if agent == "codex" {
        // Only the claims of the token are looked at, which name the user.
        let claims = value["tokens"]["id_token"].as_str()?.split('.').nth(1)?;
        let claims = URL_SAFE_NO_PAD.decode(claims.trim_end_matches('=')).ok()?;
        let claims: Value = serde_json::from_slice(&claims).ok()?;
        return said(&claims["email"])
            .or_else(|| said(&claims["https://api.openai.com/profile"]["email"]));
    }
    let account = &value["oauthAccount"];
    let email = said(&account["emailAddress"])?;
    Some(match said(&account["organizationName"]) {
        Some(organization) => format!("{email} ({organization})"),
        None => email,
    })
}

/// The file that says whose the sign-in in `directory` is. Claude Code keeps it beside its usual directory, and in a
/// directory that it was given.
pub fn identity_file(agent: &str, directory: &Path) -> PathBuf {
    if agent == "codex" {
        return directory.join("auth.json");
    }
    let inside = directory.join(".claude.json");
    if !inside.exists() && directory.file_name().is_some_and(|name| name == ".claude") {
        return directory.with_file_name(".claude.json");
    }
    inside
}

/// The e-mail address of the sign-in kept in `directory`, with the organization when it has one.
pub fn signed_in_as(agent: &str, directory: &Path) -> Option<String> {
    let text = fs::read_to_string(identity_file(agent, directory)).ok()?;
    identity(agent, &text)
}

/// The account of `agent` that `wanted` means: its name, else a name or e-mail address in any case, as Orca takes
/// `--account`. An address that several accounts were signed in with names none of them.
pub fn resolve<'a>(
    agents: &'a AgentsConfig,
    agent: &str,
    wanted: &str,
    whose: impl Fn(&Account) -> Option<String>,
) -> Result<&'a str, Failure> {
    let listed = |failure: Failure| failure.next("Run `orcxide account list` to see the accounts.");
    let accounts = || agents.accounts.iter().filter(|a| a.agent == agent);
    if let Some(account) = accounts().find(|a| a.name == wanted) {
        return Ok(&account.name);
    }
    let needle = wanted.to_lowercase();
    let matches: Vec<&str> = accounts()
        .filter(|account| {
            // The organization is told beside the address.
            let email =
                whose(account).map(|w| w.split(" (").next().unwrap_or_default().to_lowercase());
            account.name.to_lowercase() == needle || email.is_some_and(|email| email == needle)
        })
        .map(|account| account.name.as_str())
        .collect();
    match matches[..] {
        [name] => Ok(name),
        [] => Err(listed(Failure::argument(format!(
            "{agent} has no account {wanted}"
        )))),
        _ => Err(listed(Failure::argument(format!(
            "Several {agent} accounts match \"{wanted}\"; pass one of their names: {}.",
            matches.join(", ")
        )))),
    }
}

fn read(file: &Path) -> Result<DocumentMut, String> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("{}: {error}", file.display())),
    };
    text.parse()
        .map_err(|error| format!("{}: {error}", file.display()))
}

fn accounts(document: &mut DocumentMut) -> Result<&mut ArrayOfTables, String> {
    let agents = document.entry("agents").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    agents
        .as_table_mut()
        .ok_or("agents is not a table")?
        .entry("accounts")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| "agents.accounts is not written as [[agents.accounts]]".to_owned())
}

fn is(table: &Table, agent: &str, name: &str) -> bool {
    let holds = |key, text| table.get(key).and_then(Item::as_str) == Some(text);
    holds("agent", agent) && holds("name", name)
}

fn write(file: &Path, document: &DocumentMut) -> Result<(), String> {
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    fs::write(file, document.to_string()).map_err(|error| format!("{}: {error}", file.display()))
}

pub fn add(file: &Path, agent: &str, name: &str, directory: &Path) -> Result<(), String> {
    if account_kinds::kind(agent).is_none() {
        return Err(format!("{agent} has no accounts: {AGENTS_ARE}"));
    }
    if name.is_empty() {
        return Err("an account needs a name".to_owned());
    }
    let mut document = read(file)?;
    let list = accounts(&mut document)?;
    if list.iter().any(|table| is(table, agent, name)) {
        return Err(format!("{agent} has an account {name} already"));
    }
    let mut table = Table::new();
    table.insert("agent", value(agent));
    table.insert("name", value(name));
    table.insert("directory", value(directory.to_string_lossy().as_ref()));
    list.push(table);
    write(file, &document)
}

pub fn remove(file: &Path, agent: &str, name: &str) -> Result<(), String> {
    let mut document = read(file)?;
    let list = accounts(&mut document)?;
    let at = list
        .iter()
        .position(|table| is(table, agent, name))
        .ok_or_else(|| format!("{agent} has no account {name}"))?;
    list.remove(at);
    let selected = document
        .get_mut("agents")
        .and_then(|agents| agents.get_mut("selected"))
        .and_then(Item::as_table_like_mut);
    if let Some(selected) = selected
        && selected.get(agent).and_then(Item::as_str) == Some(name)
    {
        selected.remove(agent);
    }
    write(file, &document)
}

pub const SPECS: &[Spec] = &[
    Spec {
        path: "account add",
        summary: "Add an agent account by signing in on this host",
        usage: "account add [--agent claude|codex|opencode|devin|muse] [--label <name>] [--json]",
        flags: "agent label",
        notes: &[
            "Runs the agent login (`claude auth login` / `codex login`) in this terminal, then adds the account to the configuration.",
            "Codex uses device authorization so the browser can complete sign-in from a different machine.",
            "Sign in with the account you want to add (e.g. use a private/incognito browser window for a second account).",
            "--agent defaults to claude; --label defaults to the next free \"Account N\".",
        ],
        examples: &["orcxide account add", "orcxide account add --agent codex"],
        run: |call| {
            let search = std::env::var_os("PATH").unwrap_or_default();
            // With --json the answer is all of the standard output.
            let output = if call.has("json") {
                Stdio::from(std::io::stderr())
            } else {
                Stdio::inherit()
            };
            signed_in(&Places::of_user()?, call, &search, output)
        },
        ..SPEC
    },
    Spec {
        path: "account list",
        summary: "List the agent accounts on this host",
        usage: "account list [--agent claude|codex|opencode|devin|muse] [--json]",
        flags: "agent",
        notes: &[
            "Lists the accounts with the names `orcxide account select` and `orcxide account rm` accept. `system` is the agent's own sign-in outside orcxide.",
        ],
        run: |call| listed(&Config::load().map_err(Failure::runtime)?.agents, call),
        ..SPEC
    },
    Spec {
        path: "account rm",
        aliases: &["account remove"],
        summary: "Remove an agent account and its private data",
        usage: "account rm --agent claude|codex|opencode|devin|muse --account <name> --force [--json]",
        flags: "agent account force",
        switches: "force",
        notes: &[
            "Deletes the folder orcxide made for the account, with its sign-in, MCP logins and past sessions. Stop its running agents first. A folder that orcxide did not make stays on disk. System credentials are never removed.",
        ],
        run: |call| removed(&Places::of_user()?, call),
        ..SPEC
    },
];

/// The configuration, and where the folders of the accounts that orcxide makes are.
struct Places {
    file: PathBuf,
    home: PathBuf,
    /// The usual folders of the agents, which an account shares with.
    system: Option<SystemHomes>,
}

impl Places {
    fn sharing(&self) -> Option<Sharing> {
        Some(Sharing {
            accounts: self.home.clone(),
            system: self.system.clone()?,
        })
    }

    fn of_user() -> Result<Self, Failure> {
        let missing = || Failure::runtime("there is no home directory");
        Ok(Self {
            file: Config::user_file().ok_or_else(missing)?,
            home: crate::launch::accounts_of_user().ok_or_else(missing)?,
            system: SystemHomes::of_user(),
        })
    }

    fn agents(&self) -> Result<AgentsConfig, Failure> {
        let text = match fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(Failure::runtime(error)),
        };
        Ok(Config::parse(&text).map_err(Failure::runtime)?.agents)
    }
}

const AGENTS_ARE: &str = "claude, codex, opencode, devin or muse";

/// The agent, how it is called and what signs it in from a terminal.
fn provider(agent: &str) -> Result<(&'static str, &'static str, &'static [&'static str]), Failure> {
    let kind = account_kinds::kind(agent).ok_or_else(|| {
        Failure::argument(format!(
            "Unsupported --agent \"{agent}\". Use {AGENTS_ARE}."
        ))
    })?;
    // Where there is no browser: with a code.
    let login: &[&str] = match kind.id {
        "claude" => &["auth", "login"],
        "codex" => &["login", "--device-auth"],
        _ => kind.login,
    };
    Ok((kind.id, kind.title, login))
}

/// Run the sign-in of the agent with a folder of its own, and keep the account when that went well.
fn signed_in(
    places: &Places,
    call: &Call,
    search: &OsStr,
    output: Stdio,
) -> Result<Reply, Failure> {
    let (agent, title, login) = provider(call.optional("agent").unwrap_or("claude"))?;
    let program = account_kinds::sign_in_program(agent, search).map_err(|why| {
        Failure::runtime(match agent {
            "opencode" => why.replace("{}", title),
            _ => format!("Could not launch `{agent}`. Is it installed and on PATH?"),
        })
    })?;
    let known = places.agents()?.accounts;
    let taken = |name: &str| known.iter().any(|a| a.agent == agent && a.name == name);
    let name = match call.optional("label") {
        Some(name) if taken(name) || name == "system" => {
            return Err(Failure::argument(format!(
                "{title} has an account {name} already."
            )));
        }
        Some(name) => name.to_owned(),
        None => {
            let free = |name: &String| {
                !taken(name)
                    && places
                        .home
                        .join(agent)
                        .join(name)
                        .symlink_metadata()
                        .is_err()
            };
            (1..=1000)
                .map(|n| format!("Account {n}"))
                .find(free)
                .ok_or_else(|| Failure::argument("Name the account with --label."))?
        }
    };
    let directory = directory_of(&places.home, agent, &name).map_err(Failure::argument)?;
    // A directory that is there holds what is not known here, perhaps another sign-in.
    if directory.symlink_metadata().is_ok() {
        return Err(Failure::argument(format!(
            "{} is there already.",
            directory.display()
        )));
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .map_err(Failure::runtime)?;
    // Ctrl-C reaches the shell too, which takes the folder of a sign-in that was given up away.
    let done = Command::new("sh")
        .args([
            "-c",
            r#"trap 'rm -rf -- "$0"; exit 130' INT TERM HUP; "$@""#,
        ])
        .arg(&directory)
        .arg(&program)
        .args(login)
        .envs(account_kinds::sign_in_environment(agent, &directory))
        .stdout(output)
        .status();
    let added = done.map_err(Failure::runtime).and_then(|status| {
        if !status.success() {
            return Err(Failure::runtime(format!(
                "`{agent} {}` exited with code {}.",
                login.join(" "),
                status.code().unwrap_or(-1)
            )));
        }
        add(&places.file, agent, &name, &directory).map_err(Failure::runtime)
    });
    if let Err(failure) = added {
        // It was made above, for this sign-in alone.
        let _ = fs::remove_dir_all(&directory);
        return Err(failure);
    }
    let now = places.agents()?;
    if let Some(sharing) = places.sharing()
        && let Some(account) = now
            .accounts
            .iter()
            .find(|a| a.agent == agent && a.name == name)
    {
        for warning in sharing.prepare(account, now.codex_share_history) {
            eprintln!("orcxide: account sharing: {warning}");
        }
    }
    Ok(Reply {
        result: json!({"added": {"agent": agent, "id": name, "directory": directory}}),
        text: block(&now, agent, title),
    })
}

/// The accounts of one agent, as Orca writes them.
fn block(agents: &AgentsConfig, agent: &str, title: &str) -> String {
    let accounts: Vec<&Account> = agents
        .accounts
        .iter()
        .filter(|a| a.agent == agent)
        .collect();
    let selected = agents
        .selected
        .get(agent)
        .filter(|name| accounts.iter().any(|a| a.name == **name));
    let active = |is: bool| if is { " (active)" } else { "" };
    let system = format!("  system  {title} CLI login{}", active(selected.is_none()));
    if accounts.is_empty() {
        return format!("No managed {title} accounts.\n{system}");
    }
    accounts.iter().fold(
        format!("Managed {title} accounts ({}):\n{system}", accounts.len()),
        |text, account| {
            let name = &account.name;
            let said = signed_in_as(agent, &account.directory);
            let said = said.as_deref().unwrap_or(name);
            format!("{text}\n  {name}  {said}{}", active(selected == Some(name)))
        },
    )
}

fn listed(agents: &AgentsConfig, call: &Call) -> Result<Reply, Failure> {
    let wanted = match call.optional("agent") {
        Some(agent) => vec![provider(agent)?],
        None => account_kinds::KINDS
            .iter()
            .map(|kind| provider(kind.id))
            .collect::<Result<Vec<_>, _>>()?,
    };
    let mut result = serde_json::Map::new();
    for (agent, ..) in &wanted {
        let accounts: Vec<Value> = agents
            .accounts
            .iter()
            .filter(|a| a.agent == *agent)
            .map(|a| {
                let email = signed_in_as(agent, &a.directory);
                json!({"id": a.name, "label": a.name, "email": email, "directory": a.directory})
            })
            .collect();
        let active = agents.selected.get(*agent);
        result.insert(
            (*agent).to_owned(),
            json!({"accounts": accounts, "activeAccountId": active}),
        );
    }
    let text = wanted
        .iter()
        .map(|(agent, title, _)| block(agents, agent, title))
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok(Reply {
        result: Value::Object(result),
        text,
    })
}

fn removed(places: &Places, call: &Call) -> Result<Reply, Failure> {
    let (agent, title, _) = provider(call.required("agent")?)?;
    let wanted = call.required("account")?;
    if wanted == "system" {
        return Err(Failure::argument("System credentials are never removed."));
    }
    let account = places
        .agents()?
        .accounts
        .into_iter()
        .find(|a| a.agent == agent && a.name == wanted)
        .ok_or_else(|| {
            Failure::new(
                "account_not_found",
                format!("{title} has no account {wanted}."),
            )
            .next("Run `orcxide account list`.")
        })?;
    let deletes = ours(Some(&places.home), &account);
    let directory = account.directory.display();
    let shared = places.sharing().is_some_and(|sharing| {
        sharing.shares_history(&account) && !sharing.keeps_own_history(&account)
    });
    let lost = if deletes && shared {
        format!(
            "the account {wanted} and its folder {directory}, with its sign-in and MCP logins (the history it shares stays)"
        )
    } else if deletes {
        format!(
            "the account {wanted} and its folder {directory}, with its sign-in, MCP logins and past sessions"
        )
    } else {
        format!("the account {wanted} in the configuration; its folder {directory} stays on disk")
    };
    confirmed(call, &lost)?;
    remove(&places.file, agent, wanted).map_err(Failure::runtime)?;
    if deletes {
        // A link is removed, not what it leads to.
        let gone = match account.directory.symlink_metadata() {
            Ok(found) if found.is_symlink() => fs::remove_file(&account.directory),
            Ok(_) => fs::remove_dir_all(&account.directory),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        };
        gone.map_err(Failure::runtime)?;
    }
    Ok(Reply {
        result: json!({"removed": {"agent": agent, "id": wanted, "folderDeleted": deletes}}),
        text: format!("Removed the {title} account {wanted}."),
    })
}

/// The folder that orcxide makes for an account.
pub fn directory_of(home: &Path, agent: &str, name: &str) -> Result<PathBuf, String> {
    let plain = !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " -_.@+".contains(c));
    if name.is_empty() || !plain {
        return Err(tr("A name is letters, digits, spaces and - _ . @ +").to_owned());
    }
    Ok(home.join(agent).join(name))
}

/// Whether orcxide made the directory, so that removing the account may delete it.
pub fn ours(home: Option<&Path>, account: &Account) -> bool {
    home.is_some_and(|home| {
        let parent = home.join(&account.agent);
        account.directory.parent() == Some(parent.as_path())
            && account.directory.file_name().is_some()
    })
}

#[cfg(test)]
mod command_tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::cli::orca::test_call;

    fn call<'a>(command: &str, words: &[&str]) -> Call<'a> {
        test_call(command, Path::new("/"), words)
    }

    #[test]
    fn the_question_before_removing_an_account_says_what_stays() {
        let root = std::env::temp_dir().join(format!("orcxide-asked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let system = root.join("home/.claude");
        fs::create_dir_all(system.join("projects/-a")).expect("directory");
        fs::write(system.join("projects/-a/1.jsonl"), "one\n").expect("write");
        let places = Places {
            file: root.join("config.toml"),
            home: root.join("accounts"),
            system: Some(SystemHomes {
                claude: system.clone(),
                claude_state: root.join("home/.claude.json"),
                usual_claude: true,
                codex: root.join("home/.codex"),
                sqlite_set: false,
            }),
        };
        let folder = places.home.join("claude/work");
        fs::create_dir_all(folder.join("projects/-b")).expect("directory");
        fs::write(folder.join("projects/-b/2.jsonl"), "its own\n").expect("write");
        add(&places.file, "claude", "work", &folder).expect("added");
        let words = ["--agent", "claude", "--account", "work"];
        let asked = || match removed(&places, &call("account rm", &words)) {
            Ok(_) => panic!("removed unasked"),
            Err(failure) => format!("{failure:?}"),
        };

        // History of its own goes with the folder.
        assert!(asked().contains("past sessions"));
        assert!(folder.join("projects/-b/2.jsonl").exists());

        fs::remove_dir_all(folder.join("projects")).expect("removed");
        let account = &places.agents().expect("read").accounts[0];
        let sharing = places.sharing().expect("sharing");
        assert_eq!(sharing.prepare(account, true), Vec::<String>::new());
        let said = asked();
        assert!(said.contains("the history it shares stays"), "{said}");
        let forced = [&words[..], &["--force"]].concat();
        removed(&places, &call("account rm", &forced)).expect("removed");
        assert!(!folder.exists());
        let kept = fs::read_to_string(system.join("projects/-a/1.jsonl")).expect("read");
        assert_eq!(kept, "one\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_account_is_added_by_its_sign_in_and_removed_only_with_force() {
        let root = std::env::temp_dir().join(format!("orcxide-signin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("bin")).expect("directory");
        // Stands in for the agent: it signs in by writing into the folder it is given, unless told to fail.
        let claude = root.join("bin/claude");
        let script = format!(
            "#!/bin/sh\n[ -e '{}' ] && exit 3\necho \"$@\" > \"$CLAUDE_CONFIG_DIR/signed\"\n",
            root.join("fail").display()
        );
        fs::write(&claude, script).expect("script");
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).expect("mode");
        let search = std::env::join_paths([root.join("bin")]).expect("PATH");
        let places = Places {
            file: root.join("config.toml"),
            home: root.join("accounts"),
            system: None,
        };
        let add = |words: &[&str]| {
            signed_in(&places, &call("account add", words), &search, Stdio::null())
        };

        fs::write(root.join("fail"), "").expect("write");
        assert!(add(&["--label", "work"]).is_err());
        assert!(!places.home.join("claude/work").exists(), "given up");
        assert_eq!(places.agents().expect("read").accounts.len(), 0);
        fs::remove_file(root.join("fail")).expect("remove");

        add(&["--label", "work"]).expect("added");
        let folder = places.home.join("claude/work");
        assert_eq!(
            fs::read_to_string(folder.join("signed")).expect("read"),
            "auth login\n"
        );
        assert!(add(&["--label", "work"]).is_err());
        assert!(add(&["--label", "../x"]).is_err());
        assert!(add(&["--agent", "gemini"]).is_err());
        let second = add(&[]).expect("added");
        assert_eq!(second.result["added"]["id"], "Account 1");

        let agents = AgentsConfig {
            accounts: places.agents().expect("read").accounts,
            selected: [("claude".to_owned(), "work".to_owned())].into(),
            ..AgentsConfig::default()
        };
        let list = listed(&agents, &call("account list", &["--agent", "claude"])).expect("list");
        assert_eq!(
            list.text,
            "Managed Claude accounts (2):\n  system  Claude CLI login\n  work  work (active)\n  Account 1  Account 1"
        );

        let rm = |words: &[&str]| removed(&places, &call("account rm", words));
        let words = ["--agent", "claude", "--account", "work"];
        let refused = rm(&words).err().expect("kept");
        assert_eq!(refused.code, "confirmation_required");
        assert!(folder.join("signed").is_file());
        rm(&[&words[..], &["--force"]].concat()).expect("removed");
        assert!(!folder.exists());
        assert!(rm(&["--agent", "claude", "--account", "system", "--force"]).is_err());

        // A folder that orcxide did not make stays.
        let theirs = root.join("theirs");
        fs::create_dir_all(&theirs).expect("directory");
        super::add(&places.file, "codex", "mine", &theirs).expect("added");
        rm(&["--agent", "codex", "--account", "mine", "--force"]).expect("removed");
        assert!(theirs.is_dir());
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_are_added_and_removed_and_the_rest_stays() {
        let file = std::env::temp_dir()
            .join(format!("orcxide-accounts-{}", std::process::id()))
            .join("config.toml");
        write(&file, &"# mine\nfont = \"x\"\n".parse().expect("TOML")).expect("write");
        add(&file, "claude", "work", Path::new("/w")).expect("add");
        assert!(add(&file, "claude", "work", Path::new("/w")).is_err());
        assert!(add(&file, "gemini", "work", Path::new("/w")).is_err());
        let text = fs::read_to_string(&file).expect("read");
        assert!(text.starts_with("# mine\nfont = \"x\"\n"), "{text}");
        assert!(
            text.contains("[[agents.accounts]]\nagent = \"claude\""),
            "{text}"
        );
        remove(&file, "claude", "work").expect("remove");
        assert!(remove(&file, "claude", "work").is_err());
        let text = fs::read_to_string(&file).expect("read");
        assert!(!text.contains("work") && text.contains("# mine"), "{text}");
        fs::remove_dir_all(file.parent().expect("directory")).expect("remove");
    }
}

#[cfg(test)]
mod signing_in {
    use super::*;

    #[test]
    fn an_account_of_devin_is_signed_in_to_its_own_directories() {
        let root = std::env::temp_dir().join(format!("orcxide-data-add-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("bin")).expect("folder");
        // Writes its sign-in where `devin` does, and says nothing of the other folders.
        crate::stand_in::write(
            root.join("bin/devin"),
            "#!/bin/sh\n[ \"$*\" = 'auth login --force-manual-token-flow' ] || exit 2\n\
             mkdir -p \"$XDG_DATA_HOME/devin\"\necho key > \"$XDG_DATA_HOME/devin/credentials.toml\"\n",
        );
        let places = Places {
            file: root.join("config.toml"),
            home: root.join("accounts"),
            system: None,
        };
        let spec = SPECS.iter().find(|spec| spec.path == "account add");
        let spec = spec.expect("account add");
        let words = ["--agent", "devin", "--label", "work"];
        let call = crate::cli::orca::call(spec, &root, &words);
        let search = format!("{}:/usr/bin:/bin", root.join("bin").display());
        let call = call.unwrap_or_else(|failure| panic!("{failure:?}"));
        let added = signed_in(&places, &call, search.as_ref(), Stdio::null());
        assert!(added.is_ok());
        let accounts = places.agents().unwrap_or_else(|_| panic!("read")).accounts;
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].agent, "devin");
        let credential = accounts[0].directory.join("data/devin/credentials.toml");
        assert!(credential.is_file());
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod selecting {
    use super::{Account, AgentsConfig, resolve};

    #[test]
    fn an_account_is_named_by_its_name_or_its_address() {
        let account = |name: &str| Account {
            agent: "claude".to_owned(),
            name: name.to_owned(),
            directory: name.into(),
        };
        let agents = AgentsConfig {
            accounts: vec![account("Work"), account("home"), account("side")],
            ..AgentsConfig::default()
        };
        let whose = |account: &Account| {
            Some(match account.name.as_str() {
                "Work" => "a@example.test (Acme)".to_owned(),
                _ => "b@example.test".to_owned(),
            })
        };
        let found = |wanted| resolve(&agents, "claude", wanted, whose);
        assert_eq!(found("work").ok(), Some("Work"));
        assert_eq!(found("A@example.test").ok(), Some("Work"));
        assert!(found("b@example.test").is_err());
        assert!(found("nobody").is_err());
    }
}
