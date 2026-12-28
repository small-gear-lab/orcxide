// Which checks make a new result, and how the line of it reads, follow Orca (https://github.com/stablyai/orca),
// commit 7873f6ff7468:
//   src/main/github/pr-watch/pr-check-occurrence.ts
//   src/main/github/pr-watch/pr-watch-service.ts
//   src/shared/source-control/checks/pr-check-status.ts
//   src/shared/native-chat/transcript/notices/native-chat-pull-request-event.ts
//   src/renderer/src/components/native-chat/messages/notices/NativeChatPullRequestEventLine.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A line in a chat for each finished CI result of a pull request that its agent opened or pushed to.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::super::{Id, Workbench};
use super::{Chat, opened};
use crate::github::Gh;
use crate::i18n::tr;

/// How often the checks of a watched pull request are read.
const EVERY: Duration = Duration::from_secs(60);
/// How long a pull request is watched after the agent last did something with it.
const WINDOW: i64 = 14 * 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Outcome {
    Passed,
    Failed,
    Pending,
    Neutral,
}

/// One check as of the last result recorded for it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Check {
    last: Option<Outcome>,
    run: Option<String>,
    pending_seen: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Watched {
    /// When the agent last opened it or pushed to it, in seconds since 1970.
    acted: i64,
    head: String,
    checks: BTreeMap<String, Check>,
}

/// A finished result, as the chat shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Line {
    /// The address of the pull request.
    address: String,
    head: String,
    failed: bool,
    /// When it was read, in seconds since 1970.
    at: i64,
}

/// What is kept beside the status file of the agent.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    watched: BTreeMap<String, Watched>,
    lines: Vec<Line>,
}

/// What a chat knows of the checks of its pull requests.
#[derive(Debug, Default)]
pub(super) struct Watch {
    saved: Saved,
    loaded: bool,
    /// The last command that pushed or changed a pull request.
    acted: Option<String>,
    due: Option<Instant>,
    reading: bool,
}

fn file(status_file: &Path) -> PathBuf {
    status_file.with_extension("ci")
}

fn outcome(check: &Value) -> Outcome {
    let word = |name: &str| {
        check[name]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    // A status of the older kind says it in one word.
    let (mut conclusion, mut status) = (word("conclusion"), word("status"));
    if check["__typename"] == "StatusContext" {
        conclusion = word("state");
        "completed".clone_into(&mut status);
        if conclusion == "pending" || conclusion == "expected" {
            return Outcome::Pending;
        }
    }
    match conclusion.as_str() {
        "failure" | "error" | "startup_failure" | "timed_out" | "cancelled" | "stale" => {
            Outcome::Failed
        }
        "action_required" => Outcome::Pending,
        "success" => Outcome::Passed,
        // A check that was skipped did not pass.
        "skipped" => Outcome::Neutral,
        _ if status != "completed" => Outcome::Pending,
        _ => Outcome::Neutral,
    }
}

/// The checks of the rollup by name, two of one name apart, each with its outcome and its run.
fn observed(rollup: &[Value]) -> Vec<(String, Outcome, Option<String>)> {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let mut rows: Vec<_> = rollup
        .iter()
        .filter_map(|check| {
            let (name, run) = if check["__typename"] == "StatusContext" {
                (check["context"].as_str()?, text(&check["targetUrl"]))
            } else {
                (check["name"].as_str()?, text(&check["detailsUrl"]))
            };
            let workflow = check["workflowName"].as_str().unwrap_or_default();
            Some((format!("{workflow}:{name}"), outcome(check), run))
        })
        .collect();
    rows.sort_by(|a, b| a.2.cmp(&b.2));
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for row in &mut rows {
        let count = seen.entry(row.0.clone()).or_default();
        *count += 1;
        if *count > 1 {
            row.0 = format!("{}#{count}", row.0);
        }
    }
    rows
}

/// Take one reading of the checks of a head: whether it failed, when it is a new finished result.
fn take(watched: &mut Watched, head: &str, rollup: &[Value]) -> Option<bool> {
    if watched.head != head {
        head.clone_into(&mut watched.head);
        watched.checks.clear();
    }
    let observed = observed(rollup);
    let pending = observed.iter().any(|(_, o, _)| *o == Outcome::Pending);
    if observed.is_empty() || pending {
        for (name, outcome, _) in observed {
            if outcome == Outcome::Pending {
                let check = watched.checks.entry(name).or_insert(Check {
                    last: None,
                    run: None,
                    pending_seen: false,
                });
                check.pending_seen = true;
            }
        }
        return None;
    }
    let changed = observed.iter().any(|(name, outcome, run)| {
        watched.checks.get(name).is_none_or(|check| {
            check.pending_seen || check.run != *run || check.last != Some(*outcome)
        })
    });
    let failed = observed.iter().any(|(_, o, _)| *o == Outcome::Failed);
    let passed = observed.iter().any(|(_, o, _)| *o == Outcome::Passed);
    watched.checks = observed
        .into_iter()
        .map(|(name, outcome, run)| {
            let check = Check {
                last: Some(outcome),
                run,
                pending_seen: false,
            };
            (name, check)
        })
        .collect();
    (changed && (failed || passed)).then_some(failed)
}

impl Workbench {
    /// Read the checks of the pull requests of the open chats, when they are due.
    pub(in crate::workbench) fn follow_ci(&mut self, cx: &Context<Self>) {
        if !self.prefs.chat.ci_results {
            return;
        }
        let chats = self.chat.iter().chain(&self.care.beside);
        let panes: Vec<Id> = chats.map(|chat| chat.pane).collect();
        for pane in panes {
            self.follow_ci_of(pane, cx);
        }
    }

    fn follow_ci_of(&mut self, pane: Id, cx: &Context<Self>) {
        let gh = self.gh_program.clone();
        let now = super::idle::seconds_now();
        let Some(chat) = self.chat_mut(pane) else {
            return;
        };
        // What runs on a host is not asked about from here.
        let directory = chat.composer.directory().filter(|_| chat.host.is_none());
        let Some(directory) = directory.map(Path::to_path_buf) else {
            return;
        };
        let file = file(&chat.status_file);
        if !chat.ci.loaded {
            chat.ci.loaded = true;
            let saved = std::fs::read(&file).ok();
            let saved = saved.and_then(|bytes| serde_json::from_slice(&bytes).ok());
            chat.ci.saved = saved.unwrap_or_default();
        }
        for address in opened::opened(&chat.messages) {
            chat.ci
                .saved
                .watched
                .entry(address)
                .or_insert_with(|| Watched {
                    acted: now,
                    ..Watched::default()
                });
        }
        // A push may have gone to the pull request of the branch, whoever opened it.
        let acted = opened::last_change(&chat.messages).map(str::to_owned);
        let pushed = acted != chat.ci.acted;
        if pushed {
            chat.ci.acted = acted;
            chat.ci.due = None;
            for watched in chat.ci.saved.watched.values_mut() {
                watched.acted = now;
            }
        }
        chat.ci
            .saved
            .watched
            .retain(|_, watched| watched.acted + WINDOW > now);
        let due = chat.ci.due.is_none_or(|due| due <= Instant::now());
        if chat.ci.reading || !due || !pushed && chat.ci.saved.watched.is_empty() {
            return;
        }
        chat.ci.reading = true;
        chat.ci.due = Some(Instant::now() + EVERY);
        let addresses: Vec<String> = chat.ci.saved.watched.keys().cloned().collect();
        let gh = Gh::new(&gh, directory);
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    const FIELDS: &str = "url,headRefOid,statusCheckRollup";
                    let mut read: Vec<Value> = Vec::new();
                    // That of the branch, which a push of this turn may have gone to.
                    if pushed && let Ok(found) = gh.json(&["pr", "view", "--json", FIELDS]) {
                        read.push(found);
                    }
                    for address in addresses {
                        if read.iter().all(|found| found["url"] != address.as_str())
                            && let Ok(found) = gh.json(&["pr", "view", &address, "--json", FIELDS])
                        {
                            read.push(found);
                        }
                    }
                    read
                })
                .await;
            let _ = this.update(cx, |this, cx| this.checks_read(pane, &read, cx));
        })
        .detach();
    }

    fn checks_read(&mut self, pane: Id, read: &[Value], cx: &mut Context<Self>) {
        let now = super::idle::seconds_now();
        let Some(chat) = self.chat_mut(pane) else {
            return;
        };
        chat.ci.reading = false;
        for found in read {
            let (Some(address), Some(head), Some(rollup)) = (
                found["url"].as_str(),
                found["headRefOid"].as_str(),
                found["statusCheckRollup"].as_array(),
            ) else {
                continue;
            };
            if opened::pull_request(address).is_none() {
                continue;
            }
            let watched = chat
                .ci
                .saved
                .watched
                .entry(address.to_owned())
                .or_insert_with(|| Watched {
                    acted: now,
                    ..Watched::default()
                });
            if let Some(failed) = take(watched, head, rollup) {
                chat.ci.saved.lines.push(Line {
                    address: address.to_owned(),
                    head: head.to_owned(),
                    failed,
                    at: now,
                });
                cx.notify();
            }
        }
        if let Ok(saved) = serde_json::to_vec(&chat.ci.saved) {
            // Lost on a full disk, it is only said again.
            let _ = std::fs::write(file(&chat.status_file), saved);
        }
    }

    /// The lines of the results, each with its place among the rows of the chat, by its time.
    pub(super) fn ci_notes(&self, chat: &Chat, cx: &Context<Self>) -> Vec<(usize, AnyElement)> {
        if !self.prefs.chat.ci_results || chat.ci.saved.lines.is_empty() {
            return Vec::new();
        }
        let starts = super::row_times(&chat.messages, Self::works(chat));
        let lines = chat.ci.saved.lines.iter().enumerate();
        lines
            .filter_map(|(at, line)| {
                let place = crate::workbench::bot_results::place(&starts, line.at);
                Some((place, Self::ci_line(chat, at, cx)?))
            })
            .collect()
    }

    /// The line of one result: what, on which pull request, at which commit.
    fn ci_line(chat: &Chat, at: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let line = chat.ci.saved.lines.get(at)?;
        let (owner, repository, number) = opened::pull_request(&line.address)?;
        let short: String = line.head.chars().take(7).collect();
        let commit = format!(
            "https://github.com/{owner}/{repository}/commit/{}",
            line.head
        );
        let linked = |id: &str, address: String, words: String| {
            let open = Self::link_opener(cx);
            div()
                .id(SharedString::from(format!("ci-{id}-{at}")))
                .cursor_pointer()
                .hover(Styled::underline)
                .on_click(move |click, window, cx| open(&address, click, window, cx))
                .child(words)
        };
        let lead = if line.failed {
            "CI failing on"
        } else {
            "CI green on"
        };
        let theme = cx.theme();
        let row = div()
            .debug_selector(move || format!("ci-line-{at}"))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_2()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(Icon::new(IconName::GitPullRequest).size_3p5())
            .child(linked(
                "pull",
                line.address.clone(),
                format!("{} {repository}#{number}", tr(lead)),
            ))
            .child(tr("at"))
            .child(linked("commit", commit, short))
            .child(
                div()
                    .text_color(if line.failed {
                        theme.danger
                    } else {
                        theme.success
                    })
                    .child(tr(if line.failed { "failed" } else { "passed" })),
            )
            .child(div().flex_1())
            .child(
                Button::new(SharedString::from(format!("hide-ci-{at}")))
                    .debug_selector(move || format!("hide-ci-{at}"))
                    .ghost()
                    .xsmall()
                    .icon(IconName::X)
                    .tooltip(tr("Don't show CI result lines"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.put_setting("chat.ci_results", Some(false.into()), window, cx);
                    })),
            );
        Some(row.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Watched, take};

    #[test]
    fn a_line_is_made_once_for_each_finished_result() {
        let run = |status: &str, conclusion: &str, url: &str| {
            [
                json!({"__typename": "CheckRun", "name": "test", "status": status,
                "conclusion": conclusion, "detailsUrl": url}),
            ]
        };
        let mut watched = Watched::default();
        let ran = run("IN_PROGRESS", "", "u/1");
        assert_eq!(take(&mut watched, "a", &ran), None);
        let failed = run("COMPLETED", "FAILURE", "u/1");
        assert_eq!(take(&mut watched, "a", &failed), Some(true));
        assert_eq!(take(&mut watched, "a", &failed), None);
        // A rerun that no reading saw at work is a result of its own.
        assert_eq!(
            take(&mut watched, "a", &run("COMPLETED", "SUCCESS", "u/2")),
            Some(false)
        );
        assert_eq!(
            take(&mut watched, "b", &run("COMPLETED", "SKIPPED", "u/3")),
            None
        );
        assert_eq!(take(&mut watched, "c", &[]), None);
    }
}
