// `bot google-setup`, ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/cli/bots/bot-google-setup.ts
//   src/cli/specs/bot-google-setup.ts
//   src/main/runtime/rpc/methods/bots/google-setup/google-setup.ts
//   src/main/runtime/rpc/methods/bots/google-setup/write-checks.ts
//   src/shared/google/google-bot-connect-state.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The bot moves its Google setup run from its chat; its owner's cards draw from it.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};

use orcxide_core::{Bot, CardKind};
use serde_json::json;

use super::item::Caller;
use super::keep_card;
use crate::google::scopes::Choice;
use crate::google::setup::blocker::{self, Blocker};
use crate::google::setup::cards;
use crate::google::setup::key;
use crate::google::setup::runs::{Change, Refused};
use crate::google::setup::{Asked, By, Kind, Mode, NOTE_MAX, Run, Status, Step};
use crate::google::{Host, now};

const USAGE: &str = "usage:
  orcxide bot google-setup show [--json]
  orcxide bot google-setup start [--mode do-it-for-me|guide-here|guide-browser] [--page ID] [--new-app]
  orcxide bot google-setup step account|project|apis|branding|links|publish|client|connect \\
      --status active|done|skipped|failed|pending [--note TEXT]
  orcxide bot google-setup need-user STEP --note TEXT
  orcxide bot google-setup set [--account EMAIL] [--accounts A,B] [--kind work|personal] [--project ID] \\
      [--services gmail,calendar,files] [--page ID]
  orcxide bot google-setup answer path|account|kind|services|step --values A,B
  orcxide bot google-setup done
  orcxide bot google-setup fail --error TEXT
Run it from the bot's chat. The setup cards in the chat draw from this run; you can't post cards yourself.";

const KEY_MISSING: &str = "orcxide doesn't have this setup's key, so client isn't done. Your owner's card shows: \
    Make a new key · Import a key file.";

/// The flags of a command, by name without the dashes.
struct Flags<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Flags<'a> {
    fn read(words: &[&'a str], allowed: &[&str]) -> Result<Self, String> {
        let mut words = words.iter();
        let mut found = Vec::new();
        while let Some(word) = words.next() {
            let name = word
                .strip_prefix("--")
                .filter(|name| allowed.contains(name));
            let name = name.ok_or_else(|| USAGE.to_owned())?;
            let value = if name == "new-app" {
                ""
            } else {
                words.next().ok_or_else(|| USAGE.to_owned())?
            };
            found.push((name, value));
        }
        Ok(Self(found))
    }

    fn has(&self, name: &str) -> bool {
        self.0.iter().any(|(found, _)| *found == name)
    }

    fn optional(&self, name: &str) -> Option<&'a str> {
        self.0
            .iter()
            .find(|(found, _)| *found == name)
            .map(|(_, value)| *value)
    }

    /// A text of 1 to `most` characters.
    fn text(&self, name: &str, most: usize) -> Result<Option<String>, String> {
        self.optional(name)
            .map(|value| {
                let value = value.trim();
                if value.is_empty() || value.chars().count() > most {
                    return Err(format!("--{name}: 1 to {most} characters"));
                }
                Ok(value.to_owned())
            })
            .transpose()
    }

    fn required(&self, name: &str, most: usize) -> Result<String, String> {
        self.text(name, most)?
            .ok_or_else(|| format!("--{name} is required"))
    }

    fn list(&self, name: &str) -> Option<Vec<String>> {
        let values: Vec<String> = self
            .optional(name)?
            .split(',')
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .collect();
        (!values.is_empty()).then_some(values)
    }
}

fn step_named(name: &str) -> Result<Step, String> {
    Step::named(name).ok_or_else(|| {
        let all: Vec<&str> = Step::ALL.iter().map(|step| step.name()).collect();
        format!("The step is one of {}.", all.join(", "))
    })
}

fn set(words: &[&str]) -> Result<Change, String> {
    let names = ["account", "accounts", "kind", "project", "services", "page"];
    let flags = Flags::read(words, &names)?;
    if flags.0.is_empty() {
        return Err(
            "Set at least one of --account, --accounts, --kind, --project, --services or --page."
                .to_owned(),
        );
    }
    let kind = match flags.optional("kind") {
        None => None,
        Some("work") => Some(Kind::Work),
        Some("personal") => Some(Kind::Personal),
        Some(_) => return Err("--kind: work or personal".to_owned()),
    };
    let accounts = flags.list("accounts");
    if accounts
        .as_ref()
        .is_some_and(|all| all.len() > 10 || all.iter().any(|one| one.len() > 320))
    {
        return Err("--accounts: at most 10 addresses".to_owned());
    }
    let services = flags.list("services").map(|names| {
        names
            .iter()
            .map(|name| {
                Choice::ALL
                    .into_iter()
                    .find(|choice| choice.name() == name)
                    .ok_or_else(|| "--services: gmail, calendar or files".to_owned())
            })
            .collect::<Result<Vec<Choice>, String>>()
    });
    Ok(Change::Set {
        account: flags.text("account", 320)?,
        accounts,
        kind,
        project_id: flags.text("project", 120)?,
        services: services.transpose()?,
        page: flags.text("page", 200)?,
    })
}

/// The change that the words after `google-setup` ask for.
fn change(verb: &str, words: &[&str]) -> Result<Change, String> {
    // The step or the card may be given in its place or as a flag.
    let placed = match words.first() {
        Some(first) if !first.starts_with("--") => Some(*first),
        _ => None,
    };
    let rest = &words[usize::from(placed.is_some())..];
    let positional = |flags: &Flags, name: &str| {
        placed
            .or_else(|| flags.optional(name))
            .map(str::to_owned)
            .ok_or_else(|| USAGE.to_owned())
    };
    if placed.is_some() && !matches!(verb, "step" | "need-user" | "answer") {
        return Err(USAGE.to_owned());
    }
    Ok(match verb {
        "start" => {
            let flags = Flags::read(rest, &["mode", "page", "new-app"])?;
            let mode = flags.optional("mode").map(|name| {
                Mode::chosen(name)
                    .ok_or_else(|| "--mode: do-it-for-me, guide-here or guide-browser".to_owned())
            });
            Change::Start {
                mode: mode.transpose()?,
                page: flags.text("page", 200)?,
                new_app: flags.has("new-app"),
            }
        }
        "step" => {
            let flags = Flags::read(rest, &["step", "status", "note"])?;
            let status = match flags.required("status", 20)?.as_str() {
                "pending" => Status::Pending,
                "active" => Status::Active,
                "done" => Status::Done,
                "failed" => Status::Failed,
                "skipped" => Status::Skipped,
                _ => return Err("--status: active, done, skipped, failed or pending".to_owned()),
            };
            Change::Step {
                step: step_named(&positional(&flags, "step")?)?,
                status,
                note: flags.text("note", NOTE_MAX)?,
            }
        }
        "need-user" => {
            let flags = Flags::read(rest, &["step", "note"])?;
            Change::NeedUser {
                step: step_named(&positional(&flags, "step")?)?,
                note: flags.required("note", NOTE_MAX)?,
            }
        }
        "set" => set(rest)?,
        "answer" => {
            let flags = Flags::read(rest, &["card", "values"])?;
            let card = positional(&flags, "card")?;
            let card = Asked::named(&card)
                .ok_or_else(|| "The card is path, account, kind, services or step.".to_owned())?;
            let values = flags
                .list("values")
                .filter(|all| all.len() <= 20 && all.iter().all(|one| one.len() <= 320))
                .ok_or("--values needs at least one value.")?;
            Change::Answer { card, values }
        }
        "done" if rest.is_empty() => Change::Done,
        "fail" => {
            let flags = Flags::read(rest, &["error"])?;
            Change::Fail {
                error: flags.required("error", NOTE_MAX)?,
            }
        }
        _ => return Err(USAGE.to_owned()),
    })
}

/// What the owner must do now: a blocker's buttons, or the sign-in that the connect card waits for.
fn owner_lines(run: &Run, found: Option<&Blocker>) -> Vec<String> {
    if let Some(found) = found {
        return vec![
            format!("Waiting on your owner: {}", found.line()),
            format!("Your owner's card shows: {}", found.actions_line()),
        ];
    }
    if run.running() && run.current() == Some(Step::Connect) {
        return vec![
            "Waiting on your owner: sign in on the Connect Google card.".to_owned(),
            "Your owner's card shows: Sign in to Google".to_owned(),
        ];
    }
    // The bot may be in another of its chats, where the card isn't.
    if run.awaits_path() {
        return vec![
            "Waiting on your owner: pick a path on the Google setup card in the Home Chat where the setup's cards \
             are. Only they can pick Do it for me."
                .to_owned(),
        ];
    }
    Vec::new()
}

/// The run as `show` says it.
pub fn said(run: Option<&Run>, found: Option<&Blocker>, key_missing: bool) -> String {
    let Some(run) = run else {
        return "No Google setup has started for this bot.".to_owned();
    };
    let mode = match run.mode {
        Mode::Unchosen => "path not chosen yet",
        mode => mode.name(),
    };
    let mut text = format!("Google setup {}, {mode}", run.state.name());
    if let Some(step) = run.person_step {
        let _ = write!(text, ", the person does {}", step.name());
    }
    if let Some(step) = run.current()
        && run.running()
    {
        let _ = write!(text, ", on {}", step.name());
    }
    if let Some(account) = &run.account {
        let kind = run.kind.map_or_default(|k| format!(" ({})", k.name()));
        let _ = write!(text, "\nAccount: {account}{kind}");
    }
    if let Some(project) = &run.project_id {
        let _ = write!(text, "\nProject: {project}");
    }
    if let Some(services) = run.services.as_ref().filter(|s| !s.is_empty()) {
        let names: Vec<&str> = services.iter().map(|choice| choice.name()).collect();
        let _ = write!(text, "\nServices: {}", names.join(", "));
    }
    if let Some(page) = &run.browser_page_id {
        let _ = write!(text, "\nPage: {page}");
    }
    text.push_str("\nSteps:");
    for step in Step::ALL {
        let state = run.steps.get(&step);
        let by = match state.and_then(|state| state.by) {
            Some(By::Bot) => " (bot)",
            Some(By::User) => " (user)",
            None => "",
        };
        let note = state
            .and_then(|state| state.note.as_ref())
            .map_or_default(|note| format!(": {note}"));
        let status = run.status(step).name();
        let _ = write!(text, "\n  {}: {status}{by}{note}", step.name());
    }
    if !run.answers.is_empty() {
        text.push_str("\nAnswers:");
        for (card, answer) in &run.answers {
            let typed = if answer.typed { " (typed)" } else { "" };
            let _ = write!(
                text,
                "\n  {}: {}{typed}",
                card.name(),
                answer.values.join(", ")
            );
        }
    }
    if let Some(error) = &run.last_error {
        let _ = write!(text, "\nLast error: {error}");
    }
    if key_missing {
        text.push_str(
            "\nKey: orcxide doesn't have the app's key yet. Client is done only once it does.",
        );
    }
    for line in owner_lines(run, found) {
        let _ = write!(text, "\n{line}");
    }
    text
}

/// What the command needs of the computer.
pub struct Setup<'a> {
    pub host: &'a Host,
    /// Whether the browser tab of this id is one of the bot whose home is given.
    pub own_tab: &'a dyn Fn(&Path, &str) -> Result<bool, String>,
    /// Where a downloaded key may be.
    pub downloads: Option<PathBuf>,
}

/// `run` with the computer's Google and browser.
pub fn of_user(
    from: &Caller,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let host = Host::of_user()?;
    let setup = Setup {
        host: &host,
        own_tab: &crate::cli::orca::own_tab,
        downloads: crate::browser::downloads::of_user(),
    };
    run(from, &setup, words, as_json, out)
}

struct Told<'a> {
    bot: &'a Bot,
    from: &'a Caller,
    setup: &'a Setup<'a>,
}

impl Told<'_> {
    fn run(&self) -> Result<Option<Run>, String> {
        self.setup.host.store.setup_run(&self.bot.folder)
    }

    /// Change the run and write the cards that the change calls for.
    fn apply(&self, actor: By, change: &Change) -> Result<(Option<Run>, Run), Refused> {
        let store = &self.setup.host.store;
        let (before, after) = store.change_setup_run(&self.bot.folder, actor, change, now())?;
        let from = self.from.chat.as_deref();
        cards::write(store, &self.bot.home, from, before.as_ref(), &after)?;
        Ok((before, after))
    }

    /// The owner's card goes to the bottom of the chat, where only their press moves the setup.
    fn bring_forward(&self) {
        let store = &self.setup.host.store;
        let Ok(Some(run)) = self.run() else {
            return;
        };
        let from = self.from.chat.as_deref();
        if let Err(error) = cards::restore(store, &self.bot.home, from, &run, true) {
            eprintln!("orcxide: the setup cards: {error}");
        }
    }

    /// The run with where it is stuck, the owner's buttons and whether the key is missing.
    fn read(&self) -> Result<(Option<Run>, Option<Blocker>, bool), String> {
        let Some(run) = self.run()? else {
            return Ok((None, None, false));
        };
        let mut google = self.setup.host.setup_view()?;
        if run.running() && run.status(Step::Client).finished() {
            google.client_gone = self.setup.host.client_gone();
        }
        let run = cards::reconcile(&self.setup.host.store, &self.bot.home, &run, &google);
        // A command from the chat that holds the cards has a turn running.
        let turn = (self.home_chat() == self.from.chat).then_some(true);
        let found = blocker::blocker(&run, Some(&google), turn, now());
        // While client is open, so that the bot sees a missed download before it marks the step done.
        let open =
            run.running() && matches!(run.status(Step::Client), Status::Active | Status::NeedsUser);
        let missing = open && blocker::key_blocker(&run, &google).is_some();
        Ok((Some(run), found, missing))
    }

    fn home_chat(&self) -> Option<std::path::PathBuf> {
        orcxide_core::HomeChat::read(&self.bot.home).and_then(|home| home.tab)
    }

    /// The checks that only a bot's own change passes.
    fn check(&self, change: &Change) -> Result<(), String> {
        let host = self.setup.host;
        let run = self.run()?.filter(Run::running);
        match change {
            Change::Done => {
                let Some(run) = run else {
                    return Ok(());
                };
                let google = host.checked_setup_view()?;
                let steps = blocker::finished_outside(&run, &google);
                let run = if steps.is_empty() {
                    run
                } else {
                    let change = Change::FinishedOutside { steps };
                    self.apply(By::User, &change)
                        .map_or(run, |(_, marked)| marked)
                };
                if let Some(refusal) = blocker::done_refusal(&run, &google) {
                    self.bring_forward();
                    return Err(format!("{refusal} Run done again once it's sorted."));
                }
            }
            Change::Step {
                step: Step::Client,
                status: Status::Done,
                ..
            } => {
                let Some(run) = run else {
                    return Ok(());
                };
                // The key may have just landed, before the window has looked.
                if let Some(dir) = &self.setup.downloads {
                    let runs = std::slice::from_ref(&run);
                    key::take(host, dir, runs, &mut BTreeSet::new());
                }
                if blocker::key_blocker(&run, &host.setup_view()?).is_some() {
                    // The bot is past Download JSON: the key went missing, so the owner's card offers the recovery.
                    // Once, so that asking again makes no new card.
                    if run.key_missed.is_none() {
                        let _ = self.apply(By::User, &Change::KeyMissed { reason: None });
                    }
                    self.bring_forward();
                    return Err(KEY_MISSING.to_owned());
                }
            }
            _ => {}
        }
        let page = match change {
            Change::Start { page, .. } | Change::Set { page, .. } => page.as_deref(),
            _ => None,
        };
        if let Some(page) = page
            && !(self.setup.own_tab)(&self.bot.home, page)?
        {
            return Err(format!(
                "Browser page {page} isn't one of this agent's tabs. Open the setup's tab from your own folder with \
                 `tab create` and use its id."
            ));
        }
        Ok(())
    }

    /// A start when Google's app is already here: a Connect card or a line instead of a setup.
    fn routed(&self) -> Result<Option<(&'static str, String)>, String> {
        let host = self.setup.host;
        if self.run()?.is_some_and(|run| run.running()) {
            return Ok(None);
        }
        let access = host.bot_access(&self.bot.folder)?;
        let accounts = host.store.accounts()?;
        let mine = accounts.iter().filter(|a| {
            access
                .as_ref()
                .is_none_or(|access| access.may_use(&a.email))
        });
        let mine: Vec<_> = mine.collect();
        if mine.is_empty() && host.store.client()?.is_none() {
            return Ok(None);
        }
        if access.is_some() && mine.iter().any(|a| a.ended.is_none()) {
            return Ok(Some((
                "on",
                "Google is on for you and signed in; no card was shown. `orcxide google status` shows each service."
                    .to_owned(),
            )));
        }
        let card = CardKind::Connector {
            service: "google".to_owned(),
            workspace: None,
        };
        keep_card(Some(self.bot), self.from.chat.clone(), card);
        Ok(Some((
            "offer",
            "Google's app is already on this computer, so there is no app to make: your owner now sees a Connect card \
             for Google in this chat instead. End your turn; their answer reaches you."
                .to_owned(),
        )))
    }
}

pub fn run(
    from: &Caller,
    setup: &Setup<'_>,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let (Some(bot), Some(_)) = (&from.bot, &from.chat) else {
        return Err("Run this from a bot's chat.".to_owned());
    };
    let told = Told { bot, from, setup };
    let failed = |error: std::io::Error| error.to_string();
    let change = match words {
        ["show"] => None,
        [verb, rest @ ..] => Some(change(verb, rest)?),
        [] => return Err(USAGE.to_owned()),
    };
    if let Some(change) = change {
        if let Change::Start { new_app: false, .. } = change
            && let Some((routed, message)) = told.routed()?
        {
            let text = if as_json {
                json!({"routed": routed, "message": message}).to_string()
            } else {
                message
            };
            return writeln!(out, "{text}").map_err(failed);
        }
        told.check(&change)?;
        told.apply(By::Bot, &change).map_err(|refused| {
            if refused.owner_card {
                told.bring_forward();
            }
            refused.message
        })?;
    }
    let (run, found, missing) = told.read()?;
    let text = if as_json {
        let blocker = found.as_ref().map(|found| {
            let actions: Vec<String> = found.actions.iter().map(blocker::label).collect();
            json!({"line": found.line(), "actions": actions})
        });
        json!({"run": run, "blocker": blocker, "keyMissing": missing}).to_string()
    } else {
        said(run.as_ref(), found.as_ref(), missing)
    };
    writeln!(out, "{text}").map_err(failed)
}

#[cfg(test)]
mod tests {
    use orcxide_core::{Bots, ChatCards, HomeChat};

    use super::*;
    use crate::google::tests::{host, root};

    #[test]
    fn a_bot_moves_its_setup_from_its_chat() {
        let root = root("cli-setup");
        let bots = Bots::new(root.join("bots"));
        let bot = super::super::create(&bots, None, &root, "new", &[]).expect("made");
        let (host, _) = host("cli-setup-host", |_, _, _| {
            ("404 Not Found", serde_json::Value::Null)
        });
        let chat = root.join("chat");
        let home = HomeChat {
            agent: "claude".to_owned(),
            tab: Some(chat.clone()),
            session: None,
        };
        home.write(&bot.home).expect("kept");
        let from = |chat: Option<&Path>| Caller {
            bot: Some(bot.clone()),
            chat: chat.map(Into::into),
            store: None,
            gh: Vec::new(),
            chats: None,
        };
        let own = |_: &Path, page: &str| Ok(page == "mine");
        let setup = Setup {
            host: &host,
            own_tab: &own,
            downloads: None,
        };
        let ask = |chat: Option<&Path>, words: &[&str]| {
            let mut out = Vec::new();
            run(&from(chat), &setup, words, false, &mut out)
                .map(|()| String::from_utf8_lossy(&out).into_owned())
        };
        assert_eq!(
            ask(None, &["show"]),
            Err("Run this from a bot's chat.".to_owned())
        );
        let chat = Some(chat.as_path());
        assert_eq!(
            ask(chat, &["show"]).expect("none"),
            "No Google setup has started for this bot.\n"
        );
        assert!(ask(chat, &["start", "--page", "other"]).is_err());
        let said = ask(chat, &["start", "--page", "mine"]).expect("started");
        assert!(
            said.starts_with("Google setup running, guide-here, on account\n"),
            "{said}"
        );
        assert!(said.contains("Page: mine\n"), "{said}");
        assert!(
            said.contains("pick a path on the Google setup card"),
            "{said}"
        );
        let said = ask(
            chat,
            &[
                "set",
                "--account",
                "me@example.org",
                "--kind",
                "personal",
                "--services",
                "gmail,files",
            ],
        )
        .expect("set");
        assert!(
            said.contains("Account: me@example.org (personal)\n"),
            "{said}"
        );
        assert!(said.contains("Services: gmail, files\n"), "{said}");
        assert!(ask(chat, &["set"]).is_err());
        let said = ask(chat, &["step", "account", "--status", "done"]).expect("done");
        assert!(said.contains("\n  account: done (user)"), "{said}");
        ask(chat, &["step", "client", "--status", "active"]).expect("active");
        let said = ask(chat, &["show"]).expect("shown");
        assert!(
            said.contains("orcxide doesn't have the app's key yet"),
            "{said}"
        );
        // Without the key client is not done, and the owner's card says how to recover.
        assert_eq!(
            ask(chat, &["step", "client", "--status", "done"]),
            Err(KEY_MISSING.to_owned())
        );
        let said = ask(chat, &["show"]).expect("shown");
        assert!(
            said.contains("Your owner's card shows: Make a new key · Import a key file"),
            "{said}"
        );
        assert!(
            ask(chat, &["done"])
                .is_err_and(|why| why.ends_with("Run done again once it's sorted."))
        );
        assert!(ask(chat, &["answer", "step", "--values", "done,client"]).is_err());
        let said = ask(chat, &["fail", "--error", "no room"]).expect("failed");
        assert!(said.contains("Last error: no room"), "{said}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_start_where_the_app_is_already_there_shows_a_connect_card() {
        let root = root("cli-setup-routed");
        let bots = Bots::new(root.join("bots"));
        let bot = super::super::create(&bots, None, &root, "new", &[]).expect("made");
        let (host, _) = host("cli-setup-routed-host", |_, _, _| {
            ("404 Not Found", serde_json::Value::Null)
        });
        let file =
            r#"{"installed":{"client_id":"c.apps.googleusercontent.com","client_secret":"s"}}"#;
        host.import_client(file).expect("imported");
        let from = Caller {
            bot: Some(bot.clone()),
            chat: Some(root.join("chat")),
            store: None,
            gh: Vec::new(),
            chats: None,
        };
        let setup = Setup {
            host: &host,
            own_tab: &|_, _| Ok(true),
            downloads: None,
        };
        let mut out = Vec::new();
        run(&from, &setup, &["start"], false, &mut out).expect("routed");
        assert!(String::from_utf8_lossy(&out).contains("there is no app to make"));
        assert_eq!(ChatCards::new(&bot.home).list().expect("cards").len(), 1);
        assert_eq!(host.store.setup_run(&bot.folder).expect("read"), None);
        run(&from, &setup, &["start", "--new-app"], false, &mut out).expect("started");
        assert!(
            host.store
                .setup_run(&bot.folder)
                .expect("read")
                .is_some_and(|r| r.new_app)
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
