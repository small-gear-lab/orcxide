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
use crate::chat_apps::bridge::{Agents, Bridge};
use crate::chat_apps::telegram::{self, Api, Error};
use crate::chat_apps::{App, Connections, Listening, Running};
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
        let stopped = |listening| {
            let kept = bridge
                .connections
                .update(bot, app, account, |c| c.listening = listening);
            if let Err(error) = kept {
                eprintln!("orcxide: {}: {error}", app.key());
            }
        };
        match updates {
            Err(Error::Rejected) => return stopped(Listening::Rejected),
            Err(Error::Conflict) => return stopped(Listening::Conflict),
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
                    let read = telegram::incoming(account, &connection.handle, &update);
                    let Some(message) = read else {
                        continue;
                    };
                    let now = jiff::Timestamp::now().as_second();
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
                    poll(&bridge, &key.0, app, &key.1);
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
            if !busy {
                continue;
            }
            match bridge.connections.token(connection.app, &home) {
                Ok(token) => {
                    let now = jiff::Timestamp::now().as_second();
                    if let Err(error) = bridge.deliver(&connection, &Api::new(&token), now) {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connected {
    Done,
    /// The updates are delivered to this address now.
    Webhook {
        url: String,
        username: String,
    },
}
