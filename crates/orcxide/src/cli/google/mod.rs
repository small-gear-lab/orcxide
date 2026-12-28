// `google …`: the client and accounts of this computer and which bots may use them. Ported from Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/cli/specs/google.ts
//   src/cli/google/google.ts
//   src/cli/google/google-default-account.ts
//   src/cli/google/google-status-format.ts
//   src/main/runtime/rpc/methods/google/google.ts
//   src/main/runtime/rpc/methods/google/google-status-read.ts
//   src/main/runtime/rpc/google-caller-api.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the commands of Google share: who calls them, which account they act as, and the commands that set Google up.
//! Tokens never leave the computer; only the owner changes what is set up.

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use orcxide_core::{Bot, Bots};
use serde_json::{Value, json};

use crate::cli::orca::{Call, Failure, Reply, SPEC, Spec, confirmed};
use crate::google::api::Api;
use crate::google::mail::link_picks;
use crate::google::scopes::{Choice, Service};
use crate::google::store::{Access, Account, key};
use crate::google::{Host, not_allowed, off_for, readiness::State, who_can_ask_warning};

mod calendar;
mod files;
mod mail;

pub use calendar::SPECS as CALENDAR_SPECS;
pub use files::SPECS as FILE_SPECS;
pub use mail::SPECS as GMAIL_SPECS;

/// Who runs a command.
pub enum Caller {
    Owner,
    Bot(Box<Bot>),
}

impl Caller {
    /// The bot that this terminal was started for, else the one in whose home it is, else the owner.
    pub fn of(bots: &Bots, named: Option<&str>, here: &Path) -> Result<Self, Failure> {
        if let Some(folder) = named {
            // The terminal of a bot that is gone never becomes the owner's.
            let bot = bots
                .get(folder)
                .map_err(|_| Failure::argument("The bot of this chat is gone."))?;
            return Ok(Self::Bot(Box::new(bot)));
        }
        let bot = here.ancestors().find_map(|at| bots.of_home(at));
        Ok(bot.map_or(Self::Owner, |bot| Self::Bot(Box::new(bot))))
    }

    fn owner_only(&self) -> Result<(), Failure> {
        match self {
            Self::Owner => Ok(()),
            Self::Bot(_) => Err(Failure::argument(
                "Only your owner can change Google on this computer; ask them in orcxide.",
            )),
        }
    }
}

/// What the commands work on.
pub struct World {
    pub host: Host,
    pub bots: Bots,
    pub caller: Caller,
}

impl World {
    pub fn of(call: &Call) -> Result<Self, Failure> {
        let bots = crate::launch::bots_of_user()
            .ok_or_else(|| Failure::argument("there is no home directory"))?;
        let named = std::env::var(crate::launch::BOT_VARIABLE).ok();
        let caller = Caller::of(&bots, named.as_deref(), call.here)?;
        Ok(Self {
            host: Host::of_user().map_err(Failure::runtime)?,
            bots,
            caller,
        })
    }

    /// What a bot that calls may use: `None` for the owner.
    pub fn access(&self) -> Result<Option<(&Bot, Access)>, Failure> {
        let Caller::Bot(bot) = &self.caller else {
            return Ok(None);
        };
        let access = self
            .host
            .bot_access(&bot.folder)
            .map_err(Failure::runtime)?;
        let access = access.ok_or_else(|| Failure::new("runtime_error", off_for(&bot.name)))?;
        Ok(Some((bot, access)))
    }

    /// The account that a call acts as: `None` leaves it to the default of the computer.
    pub fn account(&self, wanted: Option<&str>) -> Result<Option<String>, Failure> {
        let Some((bot, access)) = self.access()? else {
            return Ok(wanted.map(str::to_owned));
        };
        if access.accounts.is_none() {
            return Ok(wanted.map(str::to_owned));
        }
        if let Some(wanted) = wanted {
            if !access.may_use(wanted) {
                return Err(Failure::argument(not_allowed(&bot.name, wanted, &access)));
            }
            return Ok(Some(wanted.to_owned()));
        }
        let computer = self
            .host
            .store
            .default_account()
            .map_err(Failure::runtime)?;
        let picked = access.default_among(computer.as_deref()).ok_or_else(|| {
            Failure::argument(format!(
                "No Google account is chosen for {}. Ask your owner to choose one in orcxide.",
                bot.name
            ))
        })?;
        Ok(Some(picked))
    }

    /// The accounts that the caller may name.
    pub fn accounts(&self) -> Result<Vec<Account>, Failure> {
        let all = self.host.store.accounts().map_err(Failure::runtime)?;
        let Caller::Bot(bot) = &self.caller else {
            return Ok(all);
        };
        let access = self
            .host
            .bot_access(&bot.folder)
            .map_err(Failure::runtime)?;
        let may = |account: &Account| access.as_ref().is_some_and(|a| a.may_use(&account.email));
        Ok(all.into_iter().filter(may).collect())
    }
}

fn client_line(client: Option<&crate::google::store::Client>) -> String {
    client.map_or_else(
        || "Google client: none yet. Add your team’s Desktop app client with `orcxide google client import <file>`.".to_owned(),
        |client| {
            let project = client.project_id.as_ref().map_or_default(|id| format!(" in project {id}"));
            format!("Google client: {}{project}", client.id)
        },
    )
}

fn account_json(account: &Account) -> Value {
    let mut said = json!({
        "email": account.email,
        "status": if account.ended.is_some() { "reconnect" } else { "connected" },
        "services": account.services,
        "checkedAt": account.checked_at,
        "connectedAt": account.connected_at,
        "app": {"clientId": account.client_id, "projectId": account.project_id},
    });
    if let Some(ended) = &account.ended {
        said["reason"] = json!(ended.reason);
        said["googleError"] = json!(ended.google);
    }
    said
}

fn account_lines(account: &Account, default: Option<&str>) -> Vec<String> {
    let email = &account.email;
    let name = if default.map(key) == Some(key(email)) {
        format!("{email} (default)")
    } else {
        email.clone()
    };
    if let Some(ended) = &account.ended {
        let google = ended
            .google
            .as_ref()
            .map_or_default(|said| format!(" Google said: {said}."));
        return vec![format!(
            "  {name}: Reconnect. {}{google} Run `orcxide google connect --account {email}`.",
            ended.reason
        )];
    }
    let services = account.services.iter().map(|service| {
        let state = match service.state {
            State::Ready => "ready",
            State::NeedsPermission => "needs permission: reconnect and allow it",
            State::ApiDisabled => "API off in your Google project",
            State::BlockedByAdmin => "blocked by your company’s Google admin",
            State::Error => "not working",
        };
        let ready = service.state == State::Ready;
        let extra = service
            .enable_url
            .as_ref()
            .or_else(|| service.detail.as_ref().filter(|_| !ready))
            .map_or_default(|extra| format!(" ({extra})"));
        format!("    {}: {state}{extra}", Service::label(service.service))
    });
    std::iter::once(format!("  {name}: connected"))
        .chain(services)
        .collect()
}

/// Read each account's services anew; a grant that Google ended shows as Reconnect.
fn check(world: &World, accounts: &[Account]) {
    for account in accounts {
        let Ok((mut fresh, token)) = world.host.fresh(&account.email, false) else {
            continue;
        };
        let Ok(tokens) = world.host.store.tokens(&fresh.email) else {
            continue;
        };
        fresh.services = crate::google::readiness::check(
            &world.host,
            &token,
            &fresh.granted,
            &fresh.choices,
            fresh.project_id.as_deref(),
        );
        fresh.checked_at = Some(crate::google::now());
        if let Some(refresh) = &tokens.refresh_token {
            let _ = world.host.store.replace(&fresh, &tokens, refresh);
        }
    }
}

pub(super) fn status(world: &World, checking: bool) -> Result<Reply, Failure> {
    let host = &world.host;
    if checking {
        check(world, &world.accounts()?);
    }
    let accounts = world.accounts()?;
    let client = host.store.client().map_err(Failure::runtime)?;
    let mut default = host.store.default_account().map_err(Failure::runtime)?;
    if let Caller::Bot(bot) = &world.caller {
        let access = host.bot_access(&bot.folder).map_err(Failure::runtime)?;
        default = match access {
            Some(access) if access.accounts.is_some() => access.default_among(default.as_deref()),
            Some(_) => default,
            None => None,
        };
    }
    let access = host.store.bots().map_err(Failure::runtime)?;
    let bots: Vec<(Bot, Access)> = world
        .bots
        .list()
        .into_iter()
        .filter_map(|bot| access.get(&bot.folder).map(|a| (bot.clone(), a.clone())))
        .collect();
    let mut lines = vec![client_line(client.as_ref())];
    lines.push(
        if accounts.is_empty() {
            "No Google account is connected on this computer."
        } else {
            "Accounts on this computer:"
        }
        .to_owned(),
    );
    lines.extend(
        accounts
            .iter()
            .flat_map(|a| account_lines(a, default.as_deref())),
    );
    let named: Vec<String> = bots
        .iter()
        .map(|(bot, access)| {
            let which = match &access.accounts {
                None => "every account".to_owned(),
                Some(list) if list.is_empty() => "no Google accounts chosen".to_owned(),
                Some(list) => list.join(", "),
            };
            format!("{} ({which})", bot.name)
        })
        .collect();
    lines.push(if named.is_empty() {
        "No bot may use Google yet. Turn one on with `orcxide google bot <bot> --on`.".to_owned()
    } else {
        format!("Bots that may use Google: {}", named.join(", "))
    });
    let client = client.map(|c| {
        json!({"clientId": c.id, "projectId": c.project_id, "source": "imported", "savedAt": c.saved_at})
    });
    let result = json!({
        "client": client,
        "accounts": accounts.iter().map(account_json).collect::<Vec<_>>(),
        "defaultAccount": default,
        "bots": bots.iter().map(|(bot, access)| {
            json!({"id": bot.folder, "name": bot.name, "accounts": access.accounts})
        }).collect::<Vec<_>>(),
    });
    Ok(Reply {
        result,
        text: lines.join("\n"),
    })
}

fn import(call: &Call, world: &World) -> Result<Reply, Failure> {
    world.caller.owner_only()?;
    let path = call.here.join(call.required("file")?);
    let file = fs::read_to_string(&path)
        .map_err(|_| Failure::argument(format!("Can't read {}.", path.display())))?;
    let parsed = crate::google::client_file::parse(&file, 0).map_err(Failure::argument)?;
    if let Some(kept) = world.host.store.client().map_err(Failure::runtime)?
        && kept.id != parsed.id
    {
        confirmed(call, &format!("the Google client {}", kept.id))?;
    }
    let client = world.host.import_client(&file).map_err(Failure::runtime)?;
    Ok(Reply {
        result: json!({"client": {"clientId": client.id, "projectId": client.project_id,
            "source": "imported", "savedAt": client.saved_at}}),
        text: format!(
            "Saved. {}\nNext: `orcxide google connect`.",
            client_line(Some(&client))
        ),
    })
}

fn export(call: &Call, world: &World) -> Result<Reply, Failure> {
    world.caller.owner_only()?;
    let path = call.here.join(call.required("out")?);
    let client = world.host.store.client().map_err(Failure::runtime)?;
    let client = client.ok_or_else(|| {
        Failure::argument("There is no Google client on this computer to export.")
    })?;
    if path.exists() {
        confirmed(call, &format!("the file {}", path.display()))?;
    }
    let written = fs::File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut file| file.write_all(crate::google::client_file::write(&client).as_bytes()));
    written.map_err(|error| Failure::runtime(format!("{}: {error}", path.display())))?;
    let shown = path.display();
    Ok(Reply {
        result: json!({"path": shown.to_string()}),
        text: format!(
            "Saved to {shown}. A teammate adds it with `orcxide google client import {shown}`."
        ),
    })
}

/// `--services gmail,calendar,files`, each once.
fn services(value: &str) -> Result<Vec<Choice>, Failure> {
    let mut picked = Vec::new();
    let mut unknown = Vec::new();
    for name in value.split(',').map(|n| n.trim().to_lowercase()) {
        match Choice::ALL.into_iter().find(|c| c.name() == name) {
            Some(choice) => picked.push(choice),
            None if name.is_empty() => {}
            None => unknown.push(name),
        }
    }
    if picked.is_empty() || !unknown.is_empty() {
        let not = if unknown.is_empty() {
            String::new()
        } else {
            format!(", not {}", unknown.join(", "))
        };
        return Err(Failure::argument(format!(
            "--services takes gmail, calendar, files (comma-separated){not}."
        )));
    }
    Ok(crate::google::scopes::ordered(picked))
}

fn connect(call: &Call, world: &World) -> Result<Reply, Failure> {
    world.caller.owner_only()?;
    let wanted = call.optional("services").map(services).transpose()?;
    let account = call.optional("account");
    let signing = world
        .host
        .sign_in(account, wanted.as_deref())
        .map_err(Failure::runtime)?;
    eprintln!(
        "Open this link in a browser on any device and sign in to Google:\n\n  {}\n\nIf the browser then ends on a \
         page that can't load, copy that page's address and paste it here.\nWaiting… (Ctrl+C to cancel)\n",
        signing.page
    );
    if !cfg!(test) {
        let _ = std::process::Command::new("xdg-open")
            .arg(&signing.page)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    let (send, pasted) = std::sync::mpsc::channel();
    if !cfg!(test) {
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
    }
    let done = signing
        .finish(&pasted, &mut |why| eprintln!("{why}"))
        .map_err(|why| Failure::new("sign_in_failed", why))?;
    let mut lines = vec![format!("Connected Google as {}.", done.email)];
    lines.extend(account_lines(&done, None).into_iter().skip(1));
    Ok(Reply {
        result: account_json(&done),
        text: lines.join("\n"),
    })
}

fn disconnect(call: &Call, world: &World) -> Result<Reply, Failure> {
    world.caller.owner_only()?;
    let email = match call.optional("account") {
        Some(email) => email.to_owned(),
        None => match world.accounts()?.as_slice() {
            [] => {
                return Err(Failure::argument(
                    "No Google account is connected on this computer.",
                ));
            }
            [one] => one.email.clone(),
            many => {
                let names: Vec<&str> = many.iter().map(|a| a.email.as_str()).collect();
                return Err(Failure::argument(format!(
                    "Name the account with --account: {}.",
                    names.join(", ")
                )));
            }
        },
    };
    confirmed(call, &format!("the sign-in to {email}"))?;
    let removed = world
        .host
        .disconnect(&email, call.has("revoke"))
        .map_err(Failure::argument)?;
    let email = &removed.email;
    let mut text = match removed.revoked {
        None => format!(
            "Removed {email} from this computer. It is still allowed at Google; add --revoke to cancel it there too."
        ),
        Some(true) => format!("Removed {email} from this computer and revoked it at Google."),
        Some(false) => format!(
            "Removed {email} from this computer, but Google didn't confirm the revoke. Remove the app at \
             https://myaccount.google.com/permissions."
        ),
    };
    if let Some(default) = &removed.default {
        let _ = write!(text, " Default account: {default}.");
    }
    Ok(Reply {
        result: json!({"removed": email, "revoked": removed.revoked, "defaultAccount": removed.default}),
        text,
    })
}

fn default_account(call: &Call, world: &World) -> Result<Reply, Failure> {
    let store = &world.host.store;
    if let Some(wanted) = call.optional("account") {
        // A bot with Google on may switch it when its owner asks, among its own.
        world.access()?;
        world.account(Some(wanted))?;
        let picked = store.set_default(wanted).map_err(Failure::argument)?;
        return Ok(Reply {
            text: format!(
                "{picked} is now the default. Commands and automation rules without --account use it."
            ),
            result: json!({"defaultAccount": picked}),
        });
    }
    let default = match world.access()? {
        Some((_, access)) if access.accounts.is_some() => access.default_among(
            store
                .default_account()
                .map_err(Failure::runtime)?
                .as_deref(),
        ),
        _ => store.default_account().map_err(Failure::runtime)?,
    };
    let text = default.as_ref().map_or_else(
        || "No Google account is connected on this computer.".to_owned(),
        |email| {
            format!(
                "{email} is the default. Commands and automation rules without --account use it."
            )
        },
    );
    Ok(Reply {
        result: json!({"defaultAccount": default}),
        text,
    })
}

/// `--accounts a@x.com,b@y.com`, each once and in small letters.
fn accounts(value: &str) -> Result<Vec<String>, Failure> {
    let mut all: Vec<String> = Vec::new();
    let mut invalid = Vec::new();
    for email in value.split(',').map(key) {
        let plain = email.split_once('@').is_some_and(|(name, domain)| {
            !name.is_empty() && !domain.is_empty() && !domain.contains('@')
        });
        if !plain || email.contains(char::is_whitespace) {
            invalid.push(email);
        } else if !all.contains(&email) {
            all.push(email);
        }
    }
    if !invalid.is_empty() {
        let said = invalid.join(", ");
        let said = if said.is_empty() {
            "an empty one"
        } else {
            &said
        };
        return Err(Failure::argument(format!(
            "--accounts takes Google account emails, comma-separated, not {said}. `orcxide google status` lists the accounts here."
        )));
    }
    Ok(all)
}

fn bot(call: &Call, world: &World) -> Result<Reply, Failure> {
    world.caller.owner_only()?;
    // An empty --accounts is refused, never read as absent, which --on would make every account.
    let listed = call.allowing_empty("accounts").map(accounts).transpose()?;
    let listed = if call.has("accounts") && listed.is_none() {
        Some(accounts("")?)
    } else {
        listed
    };
    let picked = [call.has("on"), call.has("off"), listed.is_some()];
    if picked.iter().filter(|one| **one).count() != 1 {
        return Err(Failure::argument("Pass one of --on, --off or --accounts."));
    }
    let name = call.required("bot")?;
    let bot = world
        .bots
        .find(name)
        .map_err(|error| Failure::argument(error.to_string()))?;
    let access = (!call.has("off")).then(|| Access {
        accounts: listed.clone(),
    });
    world
        .host
        .store
        .set_bot(&bot.folder, access.clone())
        .map_err(Failure::runtime)?;
    let saved = json!({"id": bot.folder, "name": bot.name, "google": access.is_some(),
        "accounts": listed});
    let Some(access) = access else {
        return Ok(Reply {
            result: json!({"bot": saved}),
            text: format!("{} can no longer use Google.", bot.name),
        });
    };
    let watching = world.bots.github().get(&bot.folder).ok().filter(|r| r.on);
    let askers = watching.map_or_default(|record| record.people);
    let warning = who_can_ask_warning(&bot.name, &askers);
    let how = access.accounts.map_or_else(
        || "Google as you, with every account on this computer".to_owned(),
        |list| format!("Google as {}", list.join(", ")),
    );
    let mut text = format!(
        "{} may now use {how}, for whoever can ask it and its automations.",
        bot.name
    );
    if let Some(warning) = &warning {
        let _ = write!(text, "\nNote: {warning} Change that in its Who can ask.");
    }
    Ok(Reply {
        result: json!({"bot": saved, "warning": warning}),
        text,
    })
}

const ON_THIS_COMPUTER: &str =
    "Google sign-ins are kept by orcxide on this computer and never leave it.";
const OWNER_ONLY: &str = "Owner only: refused from a bot's chat.";

/// The API that the command acts as. `refs` are the Gmail refs that it names: the account of a web link stands in for
/// `--account`.
fn api<'w>(call: &Call, world: &'w World, refs: &[&str]) -> Result<Api<'w>, Failure> {
    // A named account must not silently become the default one.
    let wanted = present(call, "account")?;
    // A bot with Google off is told that first.
    world.access()?;
    let linked = match wanted {
        Some(_) => None,
        None => link_picks(refs, || {
            let all = world.accounts().map_err(|failure| failure.message)?;
            Ok(all.into_iter().map(|account| account.email).collect())
        })
        .map_err(refused)?,
    };
    let account = world.account(wanted.or(linked.as_deref()))?;
    Api::new(&world.host, account.as_deref()).map_err(refused)
}

/// Why Google, or what was asked of it, said no.
fn refused(why: String) -> Failure {
    Failure::new("runtime_error", why)
}

/// The value of a flag that was passed: one without a value, as from an unset shell variable, is an error.
fn present<'a>(call: &'a Call, name: &str) -> Result<Option<&'a str>, Failure> {
    let value = call.optional(name).filter(|value| !value.trim().is_empty());
    if value.is_none() && call.has(name) {
        return Err(Failure::argument(format!("--{name} needs a value.")));
    }
    Ok(value)
}

/// Every value of a flag that lists things, each of which `split` takes apart.
fn listed(call: &Call, name: &str, split: fn(&str) -> Vec<String>) -> Result<Vec<String>, Failure> {
    let values = call.all(name);
    if values.is_empty() && call.has(name) {
        return Err(Failure::argument(format!(
            "--{name} \"\" doesn't list anything."
        )));
    }
    let mut all = Vec::new();
    for value in values {
        let entries = split(value);
        // An empty list would read as "not given", so that a revised draft kept the old recipients.
        if entries.is_empty() {
            return Err(Failure::argument(format!(
                "--{name} \"{value}\" doesn't list anything."
            )));
        }
        all.extend(entries);
    }
    Ok(all)
}

fn reply(view: &impl serde::Serialize, text: String) -> Result<Reply, Failure> {
    let result = serde_json::to_value(view).map_err(Failure::runtime)?;
    Ok(Reply { result, text })
}

/// ` --account a@x.com`, as a next command names it.
fn account_flag(account: &str) -> String {
    format!(" --account {}", crate::remotes::quoted(account))
}

pub const SPECS: &[Spec] = &[
    Spec {
        path: "google status",
        summary: "Show the Google client and accounts on this computer, which services work, and which bots may use them",
        usage: "google status [--check] [--json]",
        flags: "check",
        switches: "check",
        notes: &[
            ON_THIS_COMPUTER,
            "Each service reads Ready, Needs permission (reconnect and allow it), API off (with the Google Cloud page that turns it on), or Blocked by your company admin.",
            "--check reads each service again now instead of showing the last check.",
        ],
        examples: &["orcxide google status", "orcxide google status --check"],
        run: |call| status(&World::of(call)?, call.has("check")),
        ..SPEC
    },
    Spec {
        path: "google client import",
        summary: "Add your team's Google client (a Desktop app client file) to this computer",
        usage: "google client import <file> [--force] [--json]",
        flags: "file force",
        switches: "force",
        positional: &["file"],
        notes: &[
            "Create it once in Google Cloud Console: Credentials › Create credentials › OAuth client ID › Desktop app, then click Download JSON in the \"OAuth client created\" dialog.",
            "Web app clients, service-account keys and saved sign-ins are refused, with what to download instead.",
            "--force replaces another client that is kept.",
            OWNER_ONLY,
        ],
        examples: &["orcxide google client import ~/Downloads/client_secret_123.json"],
        run: |call| import(call, &World::of(call)?),
        ..SPEC
    },
    Spec {
        path: "google client export",
        summary: "Save this computer's Google client as a file to hand to teammates",
        usage: "google client export --out <file> [--force] [--json]",
        flags: "out force",
        switches: "force",
        notes: &[
            "Writes the Desktop app client file back out, for a teammate to `orcxide google client import`. Google treats this kind of client as public; each person still signs in to their own account.",
            "Never contains anyone’s sign-in.",
            OWNER_ONLY,
        ],
        examples: &["orcxide google client export --out ~/Desktop/acme-google-client.json"],
        run: |call| export(call, &World::of(call)?),
        ..SPEC
    },
    Spec {
        path: "google connect",
        summary: "Sign a Google account in on this computer",
        usage: "google connect [--services gmail,calendar,files] [--account <email>] [--json]",
        flags: "account services",
        notes: &[
            ON_THIS_COMPUTER,
            "Opens your browser when there is one. Otherwise sign in from the link on any device, then paste the address of the page that couldn't load back here. Only a sign-in this computer just started is accepted, for 5 minutes.",
            "--services picks what Google is asked for: gmail, calendar, files (Drive, Docs and Sheets). Without it: what the account already has, else all three. Looking people up by name is always included. Adding a service later keeps the ones already allowed.",
            "--account picks the account on Google’s page, e.g. to reconnect it or add a service. Connecting another account adds it.",
            OWNER_ONLY,
        ],
        examples: &[
            "orcxide google connect",
            "orcxide google connect --services gmail,calendar",
            "orcxide google connect --account me@example.com --services files",
        ],
        run: |call| connect(call, &World::of(call)?),
        ..SPEC
    },
    Spec {
        path: "google disconnect",
        summary: "Remove a Google account from this computer, and optionally revoke it at Google",
        usage: "google disconnect [--account <email>] [--revoke] --force [--json]",
        flags: "account revoke force",
        switches: "revoke force",
        notes: &[
            "Without --revoke the sign-in is deleted here only; Google still lists the app under your account’s third-party access. --revoke cancels it at Google too.",
            "--account is needed when more than one account is connected. Removing the default makes the oldest account left the default.",
            OWNER_ONLY,
        ],
        examples: &[
            "orcxide google disconnect --force",
            "orcxide google disconnect --account me@example.com --revoke --force",
        ],
        run: |call| disconnect(call, &World::of(call)?),
        ..SPEC
    },
    Spec {
        path: "google default",
        summary: "Show or set the Google account used when a command or automation names none",
        usage: "google default [<email>] [--json]",
        flags: "account",
        positional: &["account"],
        notes: &[
            "Without --account, Google commands and automation rules use this account. The first account connected here is the default until you pick another; removing it makes the oldest one left the default.",
            "With no email, prints the default.",
            "From a bot's chat, works once Google is on for that bot; a bot with chosen accounts sees and picks only among them.",
        ],
        examples: &[
            "orcxide google default",
            "orcxide google default me@example.com",
        ],
        run: |call| default_account(call, &World::of(call)?),
        ..SPEC
    },
    Spec {
        path: "google bot",
        summary: "Turn a bot's use of Google on or off, or choose its accounts",
        usage: "google bot <bot> --on|--off|--accounts <emails> [--json]",
        flags: "bot on off accounts",
        switches: "on off",
        positional: &["bot"],
        notes: &[
            "Off for every bot until you turn it on. A bot then uses Google as you, like gh and orcxide linear: for whoever its Who can ask lets ask it, and in its automations. Turning it on says who else can ask that bot.",
            "--on gives it every Google account on this computer, now and later; --accounts gives it only those (comma-separated). Without --account, its calls use the computer default if it has it, else the first account given.",
            OWNER_ONLY,
        ],
        examples: &[
            "orcxide google bot Scout --on",
            "orcxide google bot Scout --accounts me@work.com,me@gmail.com",
            "orcxide google bot Scout --off",
        ],
        run: |call| bot(call, &World::of(call)?),
        ..SPEC
    },
];

#[cfg(test)]
pub mod tests;
