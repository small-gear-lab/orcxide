// What is told of the runs and webhooks of the bots follows Orca (https://github.com/stablyai/orca), commit
// ff0a65441:
//   src/main/bots/automations/bot-could-not-finish.ts
//   src/main/webhooks/webhook-notice-text.ts
//   src/main/bots/core/bot-owner-notice-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Telling the owner that a run of a bot could not finish, and that a webhook of one needs a look.

use std::fs;
use std::path::Path;
use std::time::SystemTime;

use gpui_kit::{Context, Window};
use orcxide_core::{ChatResults, HomeChat};

use super::Workbench;
use crate::automations::{CallState, Ended, HOURLY, Outcome, Run, Store, waiting};
use crate::backend::{Backend, Client};
use crate::i18n::trf;

/// How many refused calls of this many seconds make a burst. Orca counts them in its cloud, which does not say when.
const REFUSALS: u32 = 10;
const BURST: i64 = 10 * 60;
const HOUR: i64 = 60 * 60;

/// Something of a bot that its owner is to hear of.
struct News {
    /// What it is of, so that it is told once.
    key: String,
    /// How long until the same key may be told again; `None` for never.
    again: Option<i64>,
    webhook: bool,
    body: String,
}

/// What happened, of the automation `name`, up to `now`.
fn news_of(store: &Store, name: &str, runs: &[Run], now: i64) -> Vec<News> {
    let mut news = Vec::new();
    for run in runs {
        let (stage, words) = match (&run.outcome, run.ended) {
            (Outcome::Failed(_), _) => ("start", "\"{}\" couldn't start."),
            (_, Some(Ended::Failed | Ended::Closed)) => ("end", "\"{}\" ended before it finished."),
            _ => continue,
        };
        news.push(News {
            key: format!("{stage}|{name}|{}|{}", run.id, run.at),
            again: None,
            webhook: false,
            body: trf(words, &[name]),
        });
    }
    let calls = store.calls(name).unwrap_or_default();
    let refused: u32 = calls
        .iter()
        .filter(|line| line.state == CallState::Refused && line.at > now - BURST)
        .map(|line| line.count)
        .sum();
    if refused >= REFUSALS {
        news.push(News {
            key: format!("refused|{name}"),
            again: Some(BURST),
            webhook: true,
            body: trf(
                "\"{}\" refused {} calls in the last 10 minutes. If you don't expect them, pause it.",
                &[name, &refused.to_string()],
            ),
        });
    }
    if calls
        .iter()
        .any(|line| line.state == CallState::OverBudget && line.at > now - HOUR)
    {
        news.push(News {
            key: format!("cap|{name}"),
            again: Some(HOUR),
            webhook: true,
            body: trf(
                "\"{}\" reached its {} runs an hour; more calls wait. To stop them, pause it.",
                &[name, &HOURLY.to_string()],
            ),
        });
    }
    news
}

/// Leave for the Home Chat of the bot at `home` what the runs of its automation `name` wait on, each wait once. A run that is the
/// Home Chat itself tells itself nothing.
fn owe_waiting(
    home: &Path,
    name: &str,
    runs: &[Run],
    now: SystemTime,
    client: Option<&Client>,
) -> std::io::Result<()> {
    let Some(chat) = HomeChat::read(home) else {
        return Ok(());
    };
    for run in runs {
        let screen = || waiting::shown(client, run);
        let Some(waiting) = waiting::of(run, now, screen) else {
            continue;
        };
        let Some(file) = run.status_file.as_deref() else {
            continue;
        };
        if chat.tab.as_deref() == Some(file) {
            continue;
        }
        let told = file.with_extension("told-owner");
        let key = format!("{} {}", waiting.name(), waiting.since);
        if fs::read_to_string(&told).is_ok_and(|said| said == key) {
            continue;
        }
        let words = waiting::notice(name, &run.id, &waiting, now);
        ChatResults::new(home).owe(&format!("waiting:{}", run.id), &words)?;
        fs::write(told, key)?;
    }
    Ok(())
}

impl Workbench {
    /// Tell what is new of the runs and webhooks of the bots. What is there when they are first read is not told.
    pub(super) fn follow_run_notices(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(store) = self.bots.automations.as_ref() else {
            return;
        };
        let (Ok(all), Ok(history)) = (store.automations(), store.history()) else {
            return;
        };
        let now = jiff::Timestamp::now().as_second();
        let client = match &self.backend {
            Backend::Daemon(client) => Some(&**client),
            Backend::Local(_) => None,
        };
        // What a second window reads is told by the first.
        if !self.is_secondary() {
            for bot in &self.bots.list {
                let automations = all.iter().filter(|a| a.directory == bot.home);
                for automation in automations {
                    let runs = history.runs.get(&automation.name);
                    let runs = runs.map_or(&[][..], Vec::as_slice);
                    if let Err(error) =
                        owe_waiting(&bot.home, &automation.name, runs, SystemTime::now(), client)
                    {
                        eprintln!("orcxide: {}: {error}", bot.home.display());
                    }
                }
            }
        }
        let mut found = Vec::new();
        for bot in &self.bots.list {
            for automation in all.iter().filter(|a| a.directory == bot.home) {
                let name = &automation.name;
                let runs = history.runs.get(name).map_or(&[][..], Vec::as_slice);
                let news = news_of(store, name, runs, now);
                found.extend(news.into_iter().map(|news| (bot.clone(), news)));
            }
        }
        let first = self.bots.run_news.is_none();
        let mut told = self.bots.run_news.take().unwrap_or_default();
        for (bot, news) in found {
            let due = told
                .get(&news.key)
                .is_none_or(|&at| news.again.is_some_and(|again| now - at >= again));
            if !due {
                continue;
            }
            told.insert(news.key, now);
            if !first {
                let title = if news.webhook {
                    trf("{}'s webhook needs a look", &[&bot.name])
                } else {
                    trf("{} couldn't finish", &[&bot.name])
                };
                self.tell_owner(&bot, title, news.body, window, cx);
            }
        }
        self.bots.run_news = Some(told);
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::{ChatResults, HomeChat};

    use gpui_kit::TestAppContext;

    use crate::automations::{CallState, Cause, Ended, Outcome, Run};
    use crate::workbench::tests::with_bots;

    #[gpui_kit::test]
    fn a_run_that_could_not_finish_and_a_webhook_that_refuses_are_told_once(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (view, cx, root) = with_bots("run-notices", cx);
        let said = root.join("said");
        let notify = root.join("notify");
        let script = format!("#!/bin/sh\necho \"$5|$6\" >> '{}'\n", said.display());
        crate::stand_in::write(&notify, &script);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.programs.notify = notify.clone();
                let store = crate::automations::Store::new(root.join("automations"));
                let bots = this.bots.store.clone().expect("store");
                let settings = orcxide_core::BotSettings {
                    agent: "claude".to_owned(),
                    model: None,
                    work: orcxide_core::OwnWork::default(),
                    effort: None,
                    directory: None,
                    permissions: None,
                    project: None,
                    paused: false,
                    muted: false,
                    notifications: orcxide_core::BotNotifications::default(),
                    secret_grants: Vec::new(),
                    items_stale: None,
                };
                bots.create("Scout", settings).expect("made");
                this.read_bots();
                let home = this.bots.list[0].home.clone();
                let automation = serde_json::from_value(serde_json::json!({
                    "name": "sweep", "schedule": "", "agent": "claude", "directory": home,
                    "prompt": "p", "precheck": null, "grace_minutes": 1, "reuse": false, "since": 0,
                }));
                store
                    .change(|all| {
                        all.push(automation.expect("automation"));
                        Ok(())
                    })
                    .expect("written");
                let now = jiff::Timestamp::now().as_second();
                let failed = Run::new(now, Outcome::Failed("no".to_owned()), Cause::Scheduled);
                store.record("sweep", failed).expect("recorded");
                this.bots.automations =
                    Some(crate::automations::Store::new(root.join("automations")));
                // What was there before is not told.
                this.follow_run_notices(window, cx);
                let mut ended = Run::new(now, Outcome::Started(1), Cause::Scheduled);
                ended.ended = Some(Ended::Failed);
                store.record("sweep", ended).expect("recorded");
                this.follow_run_notices(window, cx);
                this.follow_run_notices(window, cx);
                for _ in 0..10 {
                    let taken =
                        store.take_call("sweep", now, CallState::Refused, None, false, None);
                    taken.expect("kept");
                }
                this.follow_run_notices(window, cx);
                this.follow_run_notices(window, cx);
            });
        });
        let started = std::time::Instant::now();
        let mut lines = Vec::new();
        while lines.len() < 2 {
            assert!(started.elapsed().as_secs() < 10, "{lines:?}");
            std::thread::sleep(std::time::Duration::from_millis(10));
            let text = std::fs::read_to_string(&said).unwrap_or_default();
            lines = text.lines().map(ToOwned::to_owned).collect();
        }
        lines.sort();
        assert_eq!(
            lines,
            [
                "Scout couldn't finish|\"sweep\" ended before it finished.",
                "Scout's webhook needs a look|\"sweep\" refused 10 calls in the last 10 minutes. \
                 If you don't expect them, pause it.",
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_wait_of_a_run_is_left_for_the_home_chat_once() {
        let dir = std::env::temp_dir().join(format!("orcxide-owe-wait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("status");
        std::fs::write(&file, "waiting\n").expect("status");
        let mut run = Run::new(1, Outcome::Started(1), Cause::Manual);
        run.status_file = Some(file);
        let now = std::time::SystemTime::now();
        let kept = ChatResults::new(&dir);
        // Without a Home Chat there is no one to tell.
        super::owe_waiting(&dir, "n", std::slice::from_ref(&run), now, None).expect("owe");
        assert_eq!(kept.owed(), []);
        HomeChat::default().write(&dir).expect("home");
        super::owe_waiting(&dir, "n", std::slice::from_ref(&run), now, None).expect("owe");
        assert_eq!(kept.owed().len(), 1);
        kept.take(&format!("waiting:{}", run.id)).expect("taken");
        super::owe_waiting(&dir, "n", std::slice::from_ref(&run), now, None).expect("owe");
        assert_eq!(kept.owed(), []);
        let _ = std::fs::remove_dir_all(dir);
    }
}
