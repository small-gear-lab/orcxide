// How the updates of a bot are asked for follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/main/telegram/telegram-poller.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the daemon does for the chat apps that reach bots: it asks each app for what arrived, has the agents of the
//! daemon answer it and sends the answers back. It runs while the daemon does, with no window.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use orcxide_core::{Bot, Bots, resume_arguments};

use super::super::agent::{self, Context};
use crate::chat_apps::bridge::{Agents, Bridge, Channel, Tap};
use crate::chat_apps::lark;
use crate::chat_apps::telegram::{self, Api, Error};
use crate::chat_apps::{App, Connection, Connections, Listening, Person, Running};
use crate::launch::{bots_of_user, for_bot};

/// How often the answers are looked for.
const TICK: Duration = Duration::from_secs(2);
/// The longest wait after failed calls, in seconds.
const BACKOFF: u64 = 30;

struct Daemon {
    bots: Bots,
}

impl Agents for Daemon {
    fn start(&self, bot: &Bot, resume: Option<&str>, prompt: &str) -> Result<Running, String> {
        let context = Context::of_user()?;
        let directory = bot.settings.directory.as_ref().unwrap_or(&bot.home);
        let resume = resume.map(|id| resume_arguments(&bot.settings.agent, id));
        let mut words = vec![bot.settings.agent.as_str()];
        if let Some(resume) = &resume {
            words.push("--");
            words.extend(resume.iter().map(String::as_str));
        }
        let mut out = Vec::new();
        agent::start_in(
            &context,
            directory,
            &words,
            |launch| {
                launch.prompt = Some(prompt.to_owned());
                for_bot(launch, &self.bots, bot, false).map_err(|error| super::said(&error))?;
                if !launch.prompt_is_argument(prompt) {
                    launch
                        .arguments
                        .extend(["--".to_owned(), prompt.to_owned()]);
                }
                Ok(())
            },
            &mut out,
        )?;
        let terminal = String::from_utf8_lossy(&out)
            .trim()
            .parse()
            .map_err(|_| "no terminal was started".to_owned())?;
        let status = context
            .status_file(terminal)
            .ok_or("the agent reports nowhere")?;
        Ok(Running {
            terminal,
            daemon: context.daemon().to_string(),
            status,
        })
    }

    fn runs(&self, running: &Running) -> bool {
        Context::of_user().is_ok_and(|context| {
            context.daemon().to_string() == running.daemon
                && context.status_file(running.terminal).as_ref() == Some(&running.status)
                && !agent::has_exited(&context, running.terminal)
        })
    }

    fn give(&self, running: &Running, prompt: &str) -> Result<(), String> {
        agent::give(&Context::of_user()?, running.terminal, prompt)
    }

    fn interrupt(&self, running: &Running) -> Result<(), String> {
        agent::interrupt(&Context::of_user()?, running.terminal)
    }

    fn press(&self, running: &Running, keys: &[u8]) -> Result<(), String> {
        agent::press(&Context::of_user()?, running.terminal, keys)
    }
}

fn stopped(bridge: &Bridge, bot: &str, app: App, account: &str, listening: Listening) {
    let kept = bridge
        .connections
        .update(bot, app, account, |c| c.listening = listening);
    if let Err(error) = kept {
        eprintln!("orcxide: {}: {error}", app.key());
    }
}

/// The connection of `bot` to the Feishu/Lark app `account`, while it is listened to.
fn listened(connections: &Connections, bot: &str, account: &str) -> Option<Connection> {
    connections
        .of(bot, App::Lark)
        .filter(|c| c.account == account && c.listening == Listening::Ok)
}

fn lark_api(connection: &Connection, secret: &str) -> lark::Api {
    let region = lark::Region::of(connection.region.as_deref().unwrap_or_default());
    lark::Api::new(region, &connection.account, secret)
}

/// Give the message of an event to the bot, unless it was given before.
fn heard(
    bridge: &Bridge,
    bot: &str,
    account: &str,
    open_id: &str,
    event: &serde_json::Value,
    channel: &dyn Channel,
) {
    if let Some(tap) = lark::tapped(event) {
        // Lark names no one in an event.
        let end = tap.person.len().saturating_sub(4);
        let name = format!(
            "Feishu/Lark user {}",
            tap.person.get(end..).unwrap_or_default()
        );
        let tap = Tap {
            number: tap.number,
            index: tap.index,
            person: &tap.person,
            name: &name,
            chat: &tap.chat,
            press: "",
        };
        if let Err(error) = bridge.answered(bot, App::Lark, account, &tap, channel) {
            eprintln!("orcxide: lark: {error}");
        }
        return;
    }
    let Some(message) = lark::incoming(account, open_id, event) else {
        return;
    };
    let new = bridge
        .connections
        .update(bot, App::Lark, account, |c| c.first(&message.id));
    if !matches!(new, Ok(Some(true))) {
        return;
    }
    let now = jiff::Timestamp::now().as_second();
    if let Err(error) = bridge.handle(bot, App::Lark, account, &message, channel, now) {
        eprintln!("orcxide: lark: {error}");
    }
}

/// Hold the long connection of the Feishu/Lark app of `bot` until it is gone or its credentials are refused.
fn listen(bridge: &Bridge, bot: &str, account: &str) {
    let mut wait = 1;
    while let Some(connection) = listened(&bridge.connections, bot, account) {
        let Ok(home) = bridge.bots.get(bot).map(|bot| bot.home) else {
            return;
        };
        let held = bridge
            .connections
            .token(App::Lark, &home)
            .map_err(lark::Error::Failed)
            .and_then(|secret| {
                let api = lark_api(&connection, &secret);
                let endpoint = api.endpoint()?;
                Ok((api, endpoint))
            });
        let why = match held {
            Err(lark::Error::Rejected) => {
                return stopped(bridge, bot, App::Lark, account, Listening::Rejected);
            }
            Err(lark::Error::Failed(why)) => why,
            Ok((api, endpoint)) => {
                let open_id = connection.open_id.unwrap_or_default();
                let ended = lark::listen(
                    &endpoint,
                    || listened(&bridge.connections, bot, account).is_some(),
                    |event| {
                        wait = 1;
                        heard(bridge, bot, account, &open_id, &event, &api);
                    },
                );
                match ended {
                    Ok(()) => continue,
                    Err(why) => why,
                }
            }
        };
        eprintln!("orcxide: lark: {why}");
        thread::sleep(Duration::from_secs(wait));
        wait = (wait * 2).min(BACKOFF);
    }
}

/// Ask the updates of the connection of `bot` until it is gone or the app refuses it.
fn poll(bridge: &Bridge, bot: &str, app: App, account: &str) {
    let mut wait = 1;
    loop {
        let Some(connection) = bridge.connections.of(bot, app) else {
            return;
        };
        if connection.account != account || connection.listening != Listening::Ok {
            return;
        }
        let Ok(home) = bridge.bots.get(bot).map(|bot| bot.home) else {
            return;
        };
        let updates = match bridge.connections.token(app, &home) {
            Ok(token) => {
                let api = Api::new(&token);
                api.updates(connection.offset, telegram::POLL)
                    .map(|updates| (api, updates))
            }
            Err(error) => Err(Error::Failed(error)),
        };
        match updates {
            Err(Error::Rejected) => return stopped(bridge, bot, app, account, Listening::Rejected),
            Err(Error::Conflict) => return stopped(bridge, bot, app, account, Listening::Conflict),
            Err(Error::Later(seconds)) => thread::sleep(Duration::from_secs(seconds.min(300))),
            Err(Error::Failed(why)) => {
                eprintln!("orcxide: {}: {why}", app.key());
                thread::sleep(Duration::from_secs(wait));
                wait = (wait * 2).min(BACKOFF);
            }
            Ok((api, updates)) => {
                wait = 1;
                for update in updates {
                    let Some(id) = update["update_id"].as_i64() else {
                        continue;
                    };
                    // Kept before it is handled: a message that fails is not asked twice.
                    let kept = bridge
                        .connections
                        .update(bot, app, account, |c| c.offset = id + 1);
                    if !matches!(kept, Ok(Some(()))) {
                        return;
                    }
                    let now = jiff::Timestamp::now().as_second();
                    if let Some(stop) = telegram::stop_pressed(&update) {
                        if let Err(error) = bridge.stop(bot, account, &stop, &api) {
                            eprintln!("orcxide: {}: {error}", app.key());
                        }
                        continue;
                    }
                    if let Some(press) = telegram::pressed(account, &connection.handle, &update) {
                        if let Err(error) = bridge.pressed(bot, account, &press, &api, now) {
                            eprintln!("orcxide: {}: {error}", app.key());
                        }
                        continue;
                    }
                    let read = telegram::incoming(account, &connection.handle, &update);
                    let Some(message) = read else {
                        continue;
                    };
                    if let Err(error) = bridge.handle(bot, app, account, &message, &api, now) {
                        eprintln!("orcxide: {}: {error}", app.key());
                    }
                }
            }
        }
    }
}

/// What a thread of the daemon does for as long as the daemon lives.
pub fn run() {
    let polled: Arc<Mutex<HashSet<(String, String)>>> = Arc::default();
    let mut bridge: Option<Arc<Bridge>> = None;
    loop {
        thread::sleep(TICK);
        let Some(bots) = bots_of_user() else {
            continue;
        };
        let connections = Connections::of_user(&bots);
        let list = connections.list();
        if list.is_empty() {
            continue;
        }
        let bridge = bridge.get_or_insert_with(|| {
            let agents = Box::new(Daemon { bots: bots.clone() });
            Arc::new(Bridge::new(bots, connections, agents))
        });
        for connection in list {
            let Ok(home) = bridge.bots.get(&connection.bot).map(|bot| bot.home) else {
                continue;
            };
            let key = (connection.bot.clone(), connection.account.clone());
            let lock = || polled.lock().unwrap_or_else(PoisonError::into_inner);
            if connection.listening == Listening::Ok && lock().insert(key.clone()) {
                let (bridge, polled) = (bridge.clone(), polled.clone());
                let app = connection.app;
                thread::spawn(move || {
                    match app {
                        App::Telegram => poll(&bridge, &key.0, app, &key.1),
                        App::Lark => listen(&bridge, &key.0, &key.1),
                    }
                    polled
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&key);
                });
            }
            let busy = connection
                .conversations
                .iter()
                .any(|c| c.waiting || !c.queued.is_empty());
            if !busy && connection.posts.is_empty() {
                continue;
            }
            match bridge.connections.token(connection.app, &home) {
                Ok(token) => {
                    let channel: Box<dyn Channel> = match connection.app {
                        App::Telegram => Box::new(Api::new(&token)),
                        App::Lark => Box::new(lark_api(&connection, &token)),
                    };
                    let now = jiff::Timestamp::now().as_second();
                    if let Err(error) = bridge.deliver(&connection, channel.as_ref(), now) {
                        eprintln!("orcxide: {}: {error}", connection.app.key());
                    }
                }
                Err(error) => eprintln!("orcxide: {}: {error}", connection.app.key()),
            }
        }
    }
}

/// Connect the bot in `bot` to the Telegram bot of `token`, which claims its owner with the code that is given.
/// A webhook that gets the updates now is taken off only with `replace`.
pub fn connect(
    connections: &Connections,
    bot: &Bot,
    api: &Api,
    token: &str,
    replace: bool,
) -> Result<Connected, String> {
    let failed = |error: Error| match error {
        Error::Rejected => {
            crate::i18n::tr("Telegram didn't accept that token. Copy it again from @BotFather.")
                .to_owned()
        }
        other => crate::i18n::trf(
            "Couldn't finish connecting to Telegram. Check your connection and try again. ({})",
            &[&other.to_string()],
        ),
    };
    let me = api.me().map_err(failed)?;
    if let Some(url) = api.webhook().map_err(failed)? {
        if !replace {
            return Ok(Connected::Webhook {
                url,
                username: me.username,
            });
        }
        api.delete_webhook().map_err(failed)?;
    }
    let mut connection =
        crate::chat_apps::Connection::new(&bot.folder, App::Telegram, &me.id, &me.username);
    connection.privacy = me.privacy;
    connection
        .claim_code(jiff::Timestamp::now().as_second())
        .map_err(|error| error.to_string())?;
    connections.connect(&bot.home, connection, token)?;
    Ok(Connected::Done)
}

/// Connect the bot in `bot` to the Feishu/Lark app `app`. It is `owner`'s when the login told who made it, and is
/// claimed with a code otherwise.
pub fn connect_lark(
    connections: &Connections,
    bot: &Bot,
    api: &lark::Api,
    region: lark::Region,
    app: &str,
    secret: &str,
    owner: Option<Person>,
) -> Result<(), String> {
    let service = match region {
        lark::Region::Feishu => "Feishu",
        lark::Region::Lark => "Lark",
    };
    if !lark::app_id_is_well_formed(app) {
        return Err(refused_credentials(service));
    }
    let me = api.bot().map_err(|error| match error {
        lark::Error::Rejected => refused_credentials(service),
        lark::Error::Failed(why) => {
            format!(
                "{} {why}",
                crate::i18n::trf("Could not connect to {}.", &[service])
            )
        }
    })?;
    let name = if me.name.is_empty() {
        &bot.name
    } else {
        &me.name
    };
    let mut connection = Connection::new(&bot.folder, App::Lark, app, name);
    connection.region = Some(region.key().to_owned());
    connection.open_id = Some(me.open_id);
    connection.owner = owner;
    if connection.owner.is_none() {
        connection
            .claim_code(jiff::Timestamp::now().as_second())
            .map_err(|error| error.to_string())?;
    }
    connections.connect(&bot.home, connection, secret)
}

fn refused_credentials(service: &str) -> String {
    crate::i18n::trf(
        "Those credentials were not accepted by {}. Check the App ID, App Secret, and region.",
        &[service],
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connected {
    Done,
    /// The updates are delivered to this address now.
    Webhook {
        url: String,
        username: String,
    },
}
