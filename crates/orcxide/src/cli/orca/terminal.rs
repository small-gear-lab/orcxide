//! `orcxide terminal ...`, over the daemon that keeps the terminals.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/specs/core.ts`,
//! `src/cli/specs/terminal-send.ts`, `src/cli/specs/terminal-close.ts` and `src/cli/terminals/terminal-format.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

mod receipt;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use orcxide_protocol::SessionInfo;
use orcxide_terminal::{Session, SpawnOptions, limit};
use serde_json::{Value, json};

use super::{Call, Failure, Reply, SPEC, Spec, confirmed, visual, worktree};
use crate::backend::{Backend, Client};
use crate::cli::{agent, repositories, terminal::SIZE};
use crate::config::Config;
use crate::requests::Asked;
use crate::saved::Saved;
use crate::shell_ready;
use crate::workbench::floating::start_directory;

pub const SPECS: &[Spec] = &[
    Spec {
        path: "terminal list",
        summary: "List live orcxide-managed terminals",
        usage: "terminal list [--worktree <selector>] [--limit <n>] [--include-visual-layouts] [--json]",
        flags: "worktree limit include-visual-layouts",
        run: list,
        ..SPEC
    },
    Spec {
        path: "terminal show",
        summary: "Show terminal metadata and preview",
        usage: "terminal show [--terminal <handle>] [--json]",
        flags: "terminal",
        run: show,
        ..SPEC
    },
    Spec {
        path: "terminal read",
        summary: "Read bounded terminal output",
        usage: "terminal read [--terminal <handle>] [--cursor <cursor>] [--limit <n>] [--screen] [--json]",
        flags: "terminal limit screen",
        switches: "screen",
        notes: &[
            "Omit --terminal to target the latest terminal of the current worktree.",
            "By default this returns the lines the terminal retains, the scrollback and the screen. Use --screen to read what the terminal shows now.",
            "Use --limit to request more retained lines; the default is 120.",
        ],
        examples: &[
            "orcxide terminal read --json",
            "orcxide terminal read --terminal term_1 --screen --json",
        ],
        run: read,
        ..SPEC
    },
    Spec {
        path: "terminal send",
        summary: "Send input to a live terminal",
        usage: "terminal send [--terminal <handle>] [--text <text>] [--enter] [--interrupt] [--wait-submit <seconds>] [--retry-request <id>] [--json]",
        flags: "terminal text enter interrupt wait-submit retry-request",
        switches: "enter interrupt",
        notes: &[
            "For shells, dev servers, REPLs and your own pane. To message another agent, use orcxide orchestration; never type into its input.",
            "After an ambiguous failure, run the exact command again with the reported --retry-request ID: it sends nothing, and with --wait-submit observes the earlier prompt.",
            "Without --enter, --text is written to the terminal verbatim, so control bytes pass through.",
            "--wait-submit only observes the accepted prompt for the requested duration; it never resends. It needs --text with --enter, without --interrupt, and sees the turn of an agent that orcxide started.",
        ],
        examples: &["orcxide terminal send --terminal term_1 --text \"npm test\" --enter --json"],
        run: send,
        ..SPEC
    },
    Spec {
        path: "terminal wait",
        summary: "Wait for a terminal condition",
        usage: "terminal wait [--terminal <handle>] --for exit|tui-idle [--timeout-ms <ms>] [--json]",
        flags: "terminal for timeout-ms",
        notes: &[
            "exit waits until the process of the terminal itself ends. A command typed into a shell can finish while the shell stays open, so read the terminal to see that. tui-idle waits until an agent that orcxide started stops working.",
            "Always pass --timeout-ms. A timeout means the condition has not been met yet, not that the terminal failed.",
        ],
        examples: &["orcxide terminal wait --terminal term_1 --for exit --timeout-ms 60000 --json"],
        run: wait,
        ..SPEC
    },
    Spec {
        path: "terminal create",
        summary: "Create a terminal session in the current worktree",
        usage: "terminal create [--worktree <selector>] [--title <name>] [--command <text>] [--focus] [--keep-open] [--json]",
        flags: "worktree command title focus keep-open",
        switches: "focus keep-open",
        notes: &[
            "Creates a visible terminal tab without switching focus when a window is open; without one the terminal runs in the daemon and --title and --focus have nothing to act on. Pass --focus to switch to it.",
            "With --json, pass result.terminal.handle to --terminal.",
            "This creates a terminal and runs --command in it. To start an agent, use `orcxide agent start`.",
            "Run from an orchestration worker, the terminal closes when that worker closes; pass --keep-open to keep it.",
        ],
        examples: &[
            "orcxide terminal create --json",
            "orcxide terminal create --worktree active --command \"pnpm dev\" --json",
            "orcxide terminal create --title \"RUNNER\" --command \"npm test\"",
        ],
        run: create,
        ..SPEC
    },
    Spec {
        path: "terminal switch",
        aliases: &["terminal focus"],
        summary: "Ask orcxide to show a terminal tab",
        usage: "terminal switch [--terminal <handle>] [--json]",
        flags: "terminal",
        notes: &[
            "It asks the open window to show the terminal; agents should run it only when the user asked to switch.",
            "This is a request. With --json, result.focus.navigated: false means no window confirmed it, so do not tell the user their screen changed.",
        ],
        examples: &["orcxide terminal switch --terminal term_1"],
        run: |call| switch(&client()?, crate::requests::socket().as_deref(), call),
        ..SPEC
    },
    Spec {
        path: "terminal rename",
        summary: "Set or clear the title of a terminal tab",
        usage: "terminal rename [--terminal <handle>] [--title <text>] --force [--json]",
        flags: "terminal title force",
        switches: "force",
        notes: &[
            "Omit --title or pass an empty string to reset to the auto-generated title.",
            "A title that was given by hand is lost, so it is refused without --force.",
        ],
        examples: &["orcxide terminal rename --terminal term_1 --title \"RUNNER\" --force"],
        run: |call| rename(&client()?, crate::requests::socket().as_deref(), call),
        ..SPEC
    },
    Spec {
        path: "terminal set-pane-title",
        summary: "Set or clear the title of one terminal pane",
        usage: "terminal set-pane-title [--terminal <handle>] --title <text> --force [--json]",
        flags: "terminal title force",
        switches: "force",
        notes: &[
            "Sets the title of ONE pane. Split panes share a tab, so terminal rename cannot address one of them; use this command for a single pane.",
            "Requires an open window, which keeps the title.",
            "Pass --title \"\" to clear the pane back to its automatic title.",
            "A title that was given by hand is lost, so it is refused without --force.",
        ],
        examples: &["orcxide terminal set-pane-title --terminal term_1 --title \"RUNNER\" --force"],
        run: |call| pane_title(&client()?, crate::requests::socket().as_deref(), call),
        ..SPEC
    },
    Spec {
        path: "chat rename",
        summary: "Rename a chat tab",
        usage: "chat rename [--session <handle>] --name <text> --force [--json]",
        flags: "session name force",
        switches: "force",
        notes: &[
            "--session takes the terminal handle that `orcxide agent launch` prints. Run inside a chat, it defaults to that chat.",
            "The name shows in the tab, the same as renaming the tab by hand. A name that was given by hand is lost, so it is refused without --force.",
        ],
        examples: &["orcxide chat rename --name \"Release notes\" --force"],
        run: |call| chat_rename(&client()?, crate::requests::socket().as_deref(), call),
        ..SPEC
    },
    Spec {
        path: "terminal split",
        summary: "Split an existing terminal pane",
        usage: "terminal split [--terminal <handle>] [--direction horizontal|vertical] [--command <text>] [--keep-open] [--json]",
        flags: "terminal direction command keep-open",
        switches: "keep-open",
        notes: &[
            "Run from an orchestration worker, the new pane closes when that worker closes; pass --keep-open to keep it.",
            "--direction vertical puts the panes side by side; --direction horizontal stacks them.",
            "The open window shows the new pane, when it has the terminal that is split.",
        ],
        examples: &[
            "orcxide terminal split --terminal term_1 --direction horizontal --json",
            "orcxide terminal split --terminal term_1 --command \"codex\"",
        ],
        run: |call| split(&client()?, crate::requests::socket().as_deref(), call),
        ..SPEC
    },
    Spec {
        path: "terminal close",
        summary: "Close one terminal, its whole tab, or every terminal in a workspace",
        usage: "terminal close ([--terminal <handle>] [--tab] | --worktree <selector> --all) --force [--json]",
        flags: "terminal tab worktree all force",
        switches: "tab all force",
        notes: &[
            "What runs in a closed terminal is stopped and its output is lost, so it is refused without --force.",
            "Without --all, closes one terminal pane; add --tab to close its whole tab.",
            "With --worktree <selector> --all, stops every terminal process of that workspace.",
        ],
        examples: &[
            "orcxide terminal close --terminal term_1 --force",
            "orcxide terminal close --worktree active --all --force --json",
        ],
        run: close,
        ..SPEC
    },
];

fn client() -> Result<Client, Failure> {
    Backend::daemon().map_err(Failure::runtime)
}

fn handle(id: u64) -> String {
    format!("term_{id}")
}

/// The number in a handle, or a number alone.
pub fn number(handle: &str) -> Option<u64> {
    handle.strip_prefix("term_").unwrap_or(handle).parse().ok()
}

fn terminals(client: &Client) -> Result<Vec<SessionInfo>, Failure> {
    client.terminals().map_err(Failure::runtime)
}

fn inside(terminal: &SessionInfo, worktree: &Path) -> bool {
    terminal
        .working_directory
        .as_ref()
        .is_some_and(|directory| directory.starts_with(worktree))
}

/// The terminal that `--terminal` names; without it the one the command is given in, or else the latest one
/// of the worktree here.
fn target(client: &Client, call: &Call) -> Result<SessionInfo, Failure> {
    let all = terminals(client)?;
    let named = call
        .optional("terminal")
        .map(str::to_owned)
        .or_else(|| std::env::var("ORCXIDE_TERMINAL_HANDLE").ok());
    let found = if let Some(named) = &named {
        number(named).and_then(|id| all.into_iter().find(|t| t.session == id))
    } else {
        let here = repositories()
            .ok()
            .and_then(|all| worktree::path_of(&all, call.here, "current").ok())
            .unwrap_or_else(|| call.here.to_owned());
        all.into_iter().rfind(|t| inside(t, &here))
    };
    found.ok_or_else(|| {
        let message = named.map_or_else(
            || "No terminal is running here.".to_owned(),
            |handle| format!("No terminal has the handle {handle}."),
        );
        Failure::new("terminal_not_found", message)
            .next("Run `orcxide terminal list` to see the handles.")
    })
}

fn attach(client: &Client, id: u64) -> Result<(Session, impl Fn() -> bool), Failure> {
    let (session, events) = client.attach(id, SIZE).map_err(Failure::runtime)?;
    let ended = move || {
        std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(event, orcxide_terminal::Event::Exited))
    };
    Ok((session, ended))
}

/// The lines of a terminal, without the empty ones at the end.
pub fn lines(client: &Client, id: u64, screen: bool) -> Result<Vec<String>, Failure> {
    let (session, _ended) = attach(client, id)?;
    let mut lines = if screen {
        let snapshot = session.snapshot();
        (0..session.size().rows)
            .map(|row| snapshot.row_text(row))
            .collect()
    } else {
        session.lines()
    };
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    Ok(lines)
}

fn record(client: &Client, terminal: &SessionInfo) -> Value {
    let preview = lines(client, terminal.session, true)
        .ok()
        .and_then(|lines| lines.into_iter().rfind(|line| !line.trim().is_empty()))
        .unwrap_or_default();
    json!({
        "handle": handle(terminal.session),
        "title": terminal.title,
        "connected": true,
        "writable": true,
        "executionHostId": "local",
        "worktreePath": terminal.working_directory,
        "preview": preview,
    })
}

fn text_of<'a>(record: &'a Value, name: &str, absent: &'a str) -> &'a str {
    record[name].as_str().unwrap_or(absent)
}

/// Orca's name of the floating terminal, which `--worktree` takes too.
const FLOATING: &str = "global-floating-terminal";

fn floating(call: &Call) -> bool {
    call.optional("worktree")
        .is_some_and(|selector| selector.strip_prefix("id:").unwrap_or(selector) == FLOATING)
}

/// The sessions of the tabs of the floating terminal, as the window last kept them.
fn floating_sessions(client: &Client) -> Result<Vec<u64>, Failure> {
    let Some(layout) = client.layout().map_err(Failure::runtime)? else {
        return Ok(Vec::new());
    };
    let saved: Saved = serde_json::from_str(&layout).map_err(Failure::runtime)?;
    Ok(saved
        .floating
        .map_or_else(Vec::new, |floating| floating.sessions))
}

/// Which terminals `--worktree` names; all of them without it.
fn within(client: &Client, call: &Call) -> Result<Vec<SessionInfo>, Failure> {
    let mut all = terminals(client)?;
    if floating(call) {
        let sessions = floating_sessions(client)?;
        all.retain(|terminal| sessions.contains(&terminal.session));
    } else if let Some(within) = worktree_path(call)? {
        all.retain(|terminal| inside(terminal, &within));
    }
    Ok(all)
}

fn worktree_path(call: &Call) -> Result<Option<PathBuf>, Failure> {
    let Some(selector) = call.optional("worktree") else {
        return Ok(None);
    };
    let all = repositories().map_err(Failure::runtime)?;
    worktree::path_of(&all, call.here, selector).map(Some)
}

fn list(call: &Call) -> Result<Reply, Failure> {
    let limit = call.positive("limit")?;
    let client = client()?;
    let mut all = within(&client, call)?;
    let total = all.len();
    all.truncate(limit.map_or(total, |limit| usize::try_from(limit).unwrap_or(total)));
    let truncated = all.len() < total;
    let records: Vec<Value> = all.iter().map(|t| record(&client, t)).collect();
    let mut text = records
        .iter()
        .map(|r| {
            let preview = text_of(r, "preview", "");
            let preview = if preview.is_empty() {
                "<empty>"
            } else {
                preview
            };
            format!(
                "{}  {}  connected  host=local  {}\npreview: {preview}",
                text_of(r, "handle", ""),
                text_of(r, "title", "(untitled)"),
                text_of(r, "worktreePath", "unknown"),
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    if records.is_empty() {
        "No terminals listed.".clone_into(&mut text);
    } else if truncated {
        text = format!("{text}\ntruncated: showing {} of {total}", records.len());
    }
    let mut result = json!({"terminals": records, "totalCount": total, "truncated": truncated});
    if call.has("include-visual-layouts") {
        let listed = all.iter().map(|terminal| terminal.session).collect();
        let saved = client.layout().ok().flatten();
        let saved: Option<Saved> = saved.and_then(|layout| serde_json::from_str(&layout).ok());
        result["visualLayouts"] = saved.map_or_else(
            || json!([]),
            |saved| json!(visual::layouts(&saved, &listed)),
        );
    }
    Ok(Reply { result, text })
}

fn show(call: &Call) -> Result<Reply, Failure> {
    let client = client()?;
    let record = record(&client, &target(&client, call)?);
    let preview = text_of(&record, "preview", "");
    let text = format!(
        "handle: {}\ntitle: {}\nworktree: {}\nconnected: true\nwritable: true\npreview: {}",
        text_of(&record, "handle", ""),
        text_of(&record, "title", "(untitled)"),
        text_of(&record, "worktreePath", "unknown"),
        if preview.is_empty() {
            "<empty>"
        } else {
            preview
        },
    );
    Ok(Reply {
        result: json!({ "terminal": record }),
        text,
    })
}

fn read(call: &Call) -> Result<Reply, Failure> {
    let cursor = call.optional("cursor").map(|given| {
        given
            .parse::<u64>()
            .map_err(|_| Failure::argument("--cursor must be a non-negative integer."))
    });
    let cursor = cursor.transpose()?;
    let screen = call.has("screen");
    if screen && cursor.is_some() {
        return Err(Failure::argument("Use --cursor or --screen, not both."));
    }
    // A cursor read pages through all that is kept unless told otherwise.
    let default = if cursor.is_some() { 2000 } else { 120 };
    let limit = call.positive("limit")?.unwrap_or(default);
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let client = client()?;
    let id = target(&client, call)?.session;
    // Where the numbered lines are. Asked on a connection of its own: a daemon from before this hangs up.
    let page = (!screen)
        .then(|| self::client().ok()?.tail(id, cursor, limit).ok())
        .flatten();
    let (tail, limited, truncated) = match (cursor, &page) {
        (Some(_), Some(page)) => (page.lines.clone(), page.limited, page.truncated),
        (Some(_), None) => {
            return Err(Failure::argument(
                "The daemon that runs is too old for --cursor. Restart it.",
            ));
        }
        (None, _) => {
            let mut tail = lines(&client, id, screen)?;
            let limited = tail.len() > limit;
            tail.drain(..tail.len().saturating_sub(limit));
            (tail, limited, false)
        }
    };
    let source = if screen { "screen" } else { "stream" };
    let mut text = format!("handle: {}\nstatus: running\nsource: {source}", handle(id));
    let number = |number: u64| number.to_string();
    let next = page.as_ref().map(|page| number(page.next));
    if let Some(next) = &next {
        let _ = write!(text, "\ncursor: {next}");
    }
    if truncated {
        text.push_str("\nwarning: older output is gone");
    }
    if limited {
        text.push_str("\nwarning: output limited");
    }
    text.push_str("\n\n");
    text.push_str(&tail.join("\n"));
    Ok(Reply {
        result: json!({"terminal": {"handle": handle(id), "status": "running", "source": source,
            "tail": tail, "truncated": truncated, "limited": limited,
            "returnedLineCount": tail.len(), "nextCursor": next,
            "oldestCursor": page.as_ref().map(|page| number(page.oldest)),
            "latestCursor": page.as_ref().map(|page| number(page.latest))}}),
        text,
    })
}

fn send(call: &Call) -> Result<Reply, Failure> {
    let message = call.allowing_empty("text").unwrap_or_default();
    let (enter, interrupt) = (call.has("enter"), call.has("interrupt"));
    if message.is_empty() && !enter && !interrupt {
        return Err(Failure::argument("Pass --text, --enter or --interrupt."));
    }
    let wait = call.positive("wait-submit")?;
    if wait.is_some() && (message.is_empty() || !enter || interrupt) {
        return Err(Failure::argument(
            "--wait-submit requires --text with --enter and without --interrupt.",
        ));
    }
    if wait.is_some_and(|seconds| seconds > 3600) {
        return Err(Failure::argument(
            "--wait-submit must be at most 3600 seconds.",
        ));
    }
    // Only a prompt has a request that can be asked about again.
    let prompt = !message.is_empty() && enter && !interrupt;
    let retried = call.optional("retry-request");
    if retried.is_some() && !prompt {
        return Err(Failure::argument(
            "--retry-request requires --text with --enter and without --interrupt.",
        ));
    }
    let client = client()?;
    let id = target(&client, call)?.session;
    if let Some(request) = retried {
        let sent = receipt::earlier(&receipt::directory()?, request, id, message)?;
        let watched = wait
            .map(|seconds| Submit::before(id, Duration::from_secs(seconds)))
            .transpose()?
            .map(|submit| Submit {
                before: sent.before.clone(),
                ..submit
            });
        let text = format!(
            "Request {request} had sent its prompt to {}. Nothing was sent again.",
            handle(id)
        );
        let result = json!({"send": {"handle": handle(id), "accepted": true, "bytesWritten": 0,
            "requestId": request, "replayed": true}});
        return Ok(observed(Reply { result, text }, id, watched));
    }
    let (session, _ended) = attach(&client, id)?;
    let watched = wait
        .map(|seconds| Submit::before(id, Duration::from_secs(seconds)))
        .transpose()?;
    let request = prompt
        .then(|| {
            let before = match &watched {
                Some(submit) => submit.before.clone(),
                None => Submit::before(id, Duration::ZERO)?.before,
            };
            let request = format!("req-{}", crate::automations::Run::id());
            // Before it is sent: a retry finds what may have arrived.
            receipt::keep(
                &receipt::directory()?,
                &receipt::Receipt {
                    request: request.clone(),
                    session: id,
                    text: message.to_owned(),
                    before,
                },
            )?;
            Ok::<_, Failure>(request)
        })
        .transpose()?;
    let mut written = message.len();
    if enter && !interrupt {
        // As one paste, so that a program that takes it so does not run it line by line.
        session.paste(message);
        session.input(&b"\r"[..]);
        written += 1;
    } else {
        session.input(message.as_bytes().to_vec());
        if interrupt {
            session.input(&b"\x03"[..]);
            written += 1;
        }
    }
    // Answered after the input has arrived, so that it is not lost when this process ends.
    client.sessions().map_err(Failure::runtime)?;
    let unit = if written == 1 { "byte" } else { "bytes" };
    let mut result =
        json!({"send": {"handle": handle(id), "accepted": true, "bytesWritten": written}});
    let mut text = format!("Sent {written} {unit} to {}.", handle(id));
    if let Some(request) = request {
        let _ = write!(text, "\nrequest ID: {request}");
        result["send"]["requestId"] = json!(request);
    }
    Ok(observed(Reply { result, text }, id, watched))
}

/// `reply` with what was seen of the prompt, where it was watched.
fn observed(reply: Reply, id: u64, watched: Option<Submit>) -> Reply {
    let Reply {
        mut result,
        mut text,
    } = reply;
    if let Some(watched) = watched {
        let observed = watched.observe();
        let stages = observed.stages();
        let request = result["send"]["requestId"].as_str().map(str::to_owned);
        text = format!(
            "Prompt on {}: {}.\nprovider: {}\ndelivery observation: {}",
            handle(id),
            stages.join(" -> "),
            observed.provider,
            observed.observation,
        );
        result["send"]["prompt"] = json!({"stages": stages, "provider": observed.provider,
            "observation": observed.observation});
        if let Some(warning) = observed.warning() {
            text = format!("{text}\nwarning: {warning}");
            result["warnings"] = json!([warning]);
        }
        if let Some(request) = request {
            let _ = write!(text, "\nrequest ID: {request}");
        }
    }
    Reply { result, text }
}

/// The turn of an agent that a prompt is watched for.
struct Submit {
    agent: Option<(PathBuf, String)>,
    /// What the agent reported before the prompt, and when.
    before: (String, Option<SystemTime>),
    limit: Duration,
}

/// What was seen of the prompt.
struct Observed {
    started: bool,
    provider: String,
    observation: &'static str,
}

impl Observed {
    fn stages(&self) -> Vec<&'static str> {
        if self.started {
            vec!["input_accepted", "turn_started"]
        } else {
            vec!["input_accepted"]
        }
    }

    fn warning(&self) -> Option<&'static str> {
        match self.observation {
            "permission" => Some(
                "delivery was not observed because the provider requires permission. Resolve the permission prompt in the terminal.",
            ),
            "unsupported" => Some(
                "input was accepted, but this provider cannot report delivery. Inspect the terminal before retrying.",
            ),
            _ if self.started => None,
            _ => Some(
                "input was accepted, but no turn start was observed yet. Inspect the terminal before sending it again.",
            ),
        }
    }
}

/// What the file in which an agent reports says, and when it was written.
fn reported(file: &Path) -> (String, Option<SystemTime>) {
    let said = std::fs::read_to_string(file).unwrap_or_default();
    let written = std::fs::metadata(file).and_then(|data| data.modified());
    (said, written.ok())
}

impl Submit {
    fn before(id: u64, limit: Duration) -> Result<Self, Failure> {
        let agents = agent::Context::of_user().map_err(Failure::runtime)?;
        let agent = agent::status_file(&agents, id).zip(agent::described(&agents, id));
        let agent = agent.map(|(file, (name, _))| (file, name));
        let before = agent.as_ref().map(|(file, _)| reported(file));
        Ok(Self {
            agent,
            before: before.unwrap_or_default(),
            limit,
        })
    }

    fn observe(&self) -> Observed {
        let Some((file, provider)) = &self.agent else {
            return Observed {
                started: false,
                provider: "unsupported".to_owned(),
                observation: "unsupported",
            };
        };
        let until = Instant::now() + self.limit;
        let seen = |started, observation| Observed {
            started,
            provider: provider.clone(),
            observation,
        };
        loop {
            let now = reported(file);
            if now != self.before {
                match now.0.split_whitespace().next() {
                    // A turn that was running already says nothing of this prompt.
                    Some("working") if !self.before.0.starts_with("working") => {
                        return seen(true, "observed");
                    }
                    Some("waiting") => return seen(false, "permission"),
                    _ => {}
                }
            }
            if Instant::now() >= until {
                return seen(false, "timeout");
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

fn wait(call: &Call) -> Result<Reply, Failure> {
    let condition = call.required("for")?;
    if !["exit", "tui-idle"].contains(&condition) {
        return Err(Failure::argument("--for must be exit or tui-idle"));
    }
    let limit = call
        .positive("timeout-ms")?
        .map(|ms| Instant::now() + Duration::from_millis(ms));
    let client = client()?;
    let id = target(&client, call)?.session;
    let agents = (condition == "tui-idle")
        .then(|| agent::Context::of_user().map_err(Failure::runtime))
        .transpose()?;
    loop {
        let running = client.sessions().map_err(Failure::runtime)?.contains(&id);
        let status = if running { "running" } else { "exited" };
        let satisfied = match &agents {
            None => !running,
            Some(agents) => match agent::state_of(agents, id) {
                Some(state) => matches!(state.as_str(), "done" | "failed" | "waiting"),
                None => {
                    return Err(Failure::new(
                        "agent_state_unknown",
                        "orcxide did not start an agent in this terminal, so it cannot tell when it is idle.",
                    ));
                }
            },
        };
        if satisfied {
            return Ok(Reply {
                result: json!({"wait": {"handle": handle(id), "condition": condition,
                    "satisfied": true, "status": status}}),
                text: format!(
                    "handle: {}\ncondition: {condition}\nsatisfied: true\nstatus: {status}",
                    handle(id)
                ),
            });
        }
        if !running {
            return Err(Failure::new("terminal_exited", "Its terminal is closed."));
        }
        if limit.is_some_and(|limit| Instant::now() > limit) {
            return Err(Failure::new("timeout", "timeout"));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// A new tab of the floating terminal, which the window has to take.
fn create_floating(socket: Option<&Path>, call: &Call) -> Result<Reply, Failure> {
    let config = Config::load().map_err(Failure::runtime)?.floating;
    if !config.enabled {
        return Err(Failure::runtime("The floating terminal is off."));
    }
    // Without a window the new shell would be shown nowhere.
    if socket.is_none_or(|socket| std::os::unix::net::UnixStream::connect(socket).is_err()) {
        return Err(Failure::runtime("no window is open"));
    }
    let directory = Some(start_directory(&config))
        .filter(|directory| directory.is_dir())
        .unwrap_or_else(|| call.here.to_owned());
    let client = client()?;
    let id = spawn(&client, directory.clone(), call.optional("command"))?;
    ask_window(socket, &Asked::Float(id))?;
    Ok(Reply {
        result: json!({"terminal": {"handle": handle(id), "worktreePath": directory}}),
        text: format!("Created terminal {}.", handle(id)),
    })
}

fn create(call: &Call) -> Result<Reply, Failure> {
    if floating(call) {
        return create_floating(crate::requests::socket().as_deref(), call);
    }
    let named = worktree_path(call)?;
    let directory = named.clone().unwrap_or_else(|| call.here.to_owned());
    let workspace = named.or_else(|| {
        let all = repositories().ok()?;
        worktree::path_of(&all, call.here, "current").ok()
    });
    let client = client()?;
    let id = spawn(&client, directory.clone(), call.optional("command"))?;
    bind_unless_kept(call, id);
    let socket = crate::requests::socket();
    Ok(created(socket.as_deref(), call, id, &directory, workspace))
}

fn bind_unless_kept(call: &Call, id: u64) {
    // In tests the caller is not the terminal that runs them.
    if !call.has("keep-open") && !cfg!(test) {
        crate::cli::orchestration::bind_caller(id);
    }
}

/// Give the new terminal a tab of the open window, and say what was made.
fn created(
    socket: Option<&Path>,
    call: &Call,
    id: u64,
    directory: &Path,
    workspace: Option<PathBuf>,
) -> Reply {
    let title = call.optional("title").map(str::to_owned);
    let focus = call.has("focus");
    let asked = Asked::Tab {
        session: id,
        workspace,
        title: title.clone(),
        focus,
    };
    let shown = socket.is_some_and(|socket| crate::requests::tell(socket, &asked).is_ok());
    let surface = if shown { "visible" } else { "background" };
    let mut result = json!({"terminal": {"handle": handle(id), "worktreePath": directory,
        "title": title, "surface": surface}});
    let note = title
        .as_ref()
        .map_or_else(String::new, |title| format!(" (title: \"{title}\")"));
    let mut text = format!("Created terminal {}{note} [{surface}]", handle(id));
    if !shown && (title.is_some() || focus) {
        let warning = "No window is open, so it has no tab to title or to switch to.";
        text = format!("{text}\nwarning: {warning}");
        result["terminal"]["warning"] = json!(warning);
    }
    Reply { result, text }
}

/// Ask the open window for something.
fn ask_window(socket: Option<&Path>, asked: &Asked) -> Result<(), Failure> {
    socket
        .ok_or_else(|| "there is no runtime directory".to_owned())
        .and_then(|socket| crate::requests::tell(socket, asked))
        .map_err(Failure::runtime)
}

fn switch(client: &Client, socket: Option<&Path>, call: &Call) -> Result<Reply, Failure> {
    let id = target(client, call)?.session;
    ask_window(socket, &Asked::Show(id))?;
    Ok(Reply {
        result: json!({"focus": {"handle": handle(id), "navigated": false}}),
        text: format!("Asked the window to show terminal {}.", handle(id)),
    })
}

fn rename(client: &Client, socket: Option<&Path>, call: &Call) -> Result<Reply, Failure> {
    let id = target(client, call)?.session;
    let title = call.optional("title").unwrap_or_default().to_owned();
    confirmed(
        call,
        &format!("a title given by hand to the tab of {}", handle(id)),
    )?;
    let text = if title.is_empty() {
        format!("Asked the window to reset the title of {}.", handle(id))
    } else {
        format!("Asked the window to name {} \"{title}\".", handle(id))
    };
    let result = json!({"rename": {"handle": handle(id), "title": title}});
    ask_window(socket, &Asked::Rename { session: id, title })?;
    Ok(Reply { result, text })
}

fn pane_title(client: &Client, socket: Option<&Path>, call: &Call) -> Result<Reply, Failure> {
    let Some(title) = call.allowing_empty("title") else {
        return Err(Failure::argument("Missing required --title"));
    };
    let title = title.trim().to_owned();
    let id = target(client, call)?.session;
    confirmed(
        call,
        &format!("a title given by hand to the pane of {}", handle(id)),
    )?;
    let text = if title.is_empty() {
        format!(
            "Asked the window to reset the pane title of {}.",
            handle(id)
        )
    } else {
        format!(
            "Asked the window to name the pane of {} \"{title}\".",
            handle(id)
        )
    };
    let result = json!({"setPaneTitle": {"handle": handle(id), "title": title}});
    ask_window(socket, &Asked::PaneTitle { session: id, title })?;
    Ok(Reply { result, text })
}

fn chat_rename(client: &Client, socket: Option<&Path>, call: &Call) -> Result<Reply, Failure> {
    let name = call.required("name")?.trim().to_owned();
    let named = call
        .optional("session")
        .map(str::to_owned)
        .or_else(|| std::env::var("ORCXIDE_TERMINAL_HANDLE").ok());
    let Some(named) = named else {
        return Err(Failure::argument("Missing required --session"));
    };
    let all = terminals(client)?;
    let id = number(&named)
        .filter(|id| all.iter().any(|terminal| terminal.session == *id))
        .ok_or_else(|| {
            Failure::new(
                "session_not_found",
                format!("No chat has the session \"{named}\"."),
            )
        })?;
    confirmed(
        call,
        &format!("a name given by hand to the tab of {}", handle(id)),
    )?;
    let result = json!({"rename": {"session": handle(id), "name": name}});
    let text = format!(
        "Asked the window to name the chat of {} \"{name}\".",
        handle(id)
    );
    ask_window(
        socket,
        &Asked::Rename {
            session: id,
            title: name,
        },
    )?;
    Ok(Reply { result, text })
}

/// The terminals of the tab that `session` is a pane of, as the window last kept its tabs.
fn tab_of(layout: &str, session: u64) -> Result<Vec<u64>, Failure> {
    let saved: Saved = serde_json::from_str(layout).map_err(Failure::runtime)?;
    let beside = saved.windows.into_iter().flat_map(|w| w.workspaces);
    saved
        .workspaces
        .into_iter()
        .chain(beside)
        .flat_map(|workspace| workspace.tabs)
        .map(|tab| tab.layout.panes())
        .find(|panes| panes.contains(&session))
        .ok_or_else(|| {
            Failure::new(
                "terminal_tab_not_found",
                format!("No tab of a window has {}.", handle(session)),
            )
            .next("Close it without --tab.")
        })
}

fn split(client: &Client, socket: Option<&Path>, call: &Call) -> Result<Reply, Failure> {
    let below = match call.optional("direction") {
        None | Some("horizontal") => true,
        Some("vertical") => false,
        Some(_) => {
            return Err(Failure::argument(
                "--direction must be horizontal or vertical",
            ));
        }
    };
    let beside = target(client, call)?;
    // Without a window the new shell would be shown nowhere.
    if socket.is_none_or(|socket| std::os::unix::net::UnixStream::connect(socket).is_err()) {
        return Err(Failure::runtime("no window is open"));
    }
    let directory = beside
        .working_directory
        .clone()
        .unwrap_or_else(|| call.here.to_owned());
    let id = spawn(client, directory, call.optional("command"))?;
    bind_unless_kept(call, id);
    ask_window(
        socket,
        &Asked::Split {
            beside: beside.session,
            below,
            session: id,
        },
    )?;
    Ok(Reply {
        result: json!({"split": {"handle": handle(id), "from": handle(beside.session)}}),
        text: format!("Split {}: {}.", handle(beside.session), handle(id)),
    })
}

/// Type `command` into a new shell, with its Enter, once the shell takes it.
fn enter(session: &Session, command: &str) {
    let mut waiting = shell_ready::Waiting::default();
    loop {
        thread::sleep(shell_ready::LOOK);
        if waiting.look(session.takes_paste(), session.retained_text()) {
            break;
        }
    }
    session.paste(command);
    session.input(&b"\r"[..]);
}

/// A new shell of the daemon, with a command typed into it.
fn spawn(client: &Client, directory: PathBuf, command: Option<&str>) -> Result<u64, Failure> {
    let mut options = SpawnOptions {
        environment: Vec::new(),
        command: None,
        working_directory: Some(directory),
    };
    limit(&mut options, crate::config::terminal_limit());
    let ((session, _events), id) = client
        .spawn(options, None, SIZE)
        .map_err(Failure::runtime)?;
    if let Some(command) = command {
        enter(&session, command);
    }
    client.sessions().map_err(Failure::runtime)?;
    Ok(id)
}

fn close(call: &Call) -> Result<Reply, Failure> {
    let named = call.optional("worktree").is_some();
    if named != call.has("all") {
        return Err(Failure::argument("--worktree and --all go together."));
    }
    if named && call.has("terminal") {
        return Err(Failure::argument(
            "Pass --terminal, or --worktree with --all, not both.",
        ));
    }
    if named && call.has("tab") {
        return Err(Failure::argument(
            "Pass --tab with --terminal, not with --all.",
        ));
    }
    let client = client()?;
    let closing = if named {
        within(&client, call)?
    } else if call.has("tab") {
        let session = target(&client, call)?.session;
        let layout = client
            .layout()
            .map_err(Failure::runtime)?
            .unwrap_or_default();
        let panes = tab_of(&layout, session)?;
        let mut all = terminals(&client)?;
        all.retain(|terminal| panes.contains(&terminal.session));
        all
    } else {
        vec![target(&client, call)?]
    };
    stop(&client, call, &closing)
}

/// Close the terminal of the session `id`, as `terminal close` does.
pub fn close_session(client: &Client, call: &Call, id: u64) -> Result<Reply, Failure> {
    let (_attached, _events) = client.attach(id, SIZE).map_err(Failure::runtime)?;
    let mut all = terminals(client)?;
    all.retain(|terminal| terminal.session == id);
    stop(client, call, &all)
}

/// Close the terminals, saying what that stops by what they show last.
fn stop(client: &Client, call: &Call, closing: &[SessionInfo]) -> Result<Reply, Failure> {
    let records: Vec<Value> = closing.iter().map(|t| record(client, t)).collect();
    if !records.is_empty() {
        let lost: Vec<String> = records
            .iter()
            .map(|r| {
                format!(
                    "what runs in {} ({}) and its output; it last showed: {}",
                    text_of(r, "handle", ""),
                    text_of(r, "title", "untitled"),
                    text_of(r, "preview", "<empty>")
                )
            })
            .collect();
        confirmed(call, &lost.join("; "))?;
    }
    let mut closed = Vec::new();
    for (terminal, record) in closing.iter().zip(records) {
        let (mut session, _events) = client
            .attach(terminal.session, SIZE)
            .map_err(Failure::runtime)?;
        session.close();
        closed.push(record);
    }
    client.sessions().map_err(Failure::runtime)?;
    let mut text = closed
        .iter()
        .map(|r| {
            format!(
                "Closed terminal {}; it last showed: {}",
                text_of(r, "handle", ""),
                text_of(r, "preview", "<empty>")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    if closed.is_empty() {
        "No terminals to close.".clone_into(&mut text);
    }
    Ok(Reply {
        result: json!({"close": {"closed": closed}}),
        text,
    })
}

#[cfg(test)]
mod tests {
    use orcxide_core::Places;
    use orcxide_protocol::{ConnectError, Frame, RuntimeDirectory};

    use super::*;

    #[test]
    fn the_terminals_of_a_tab_are_found_in_any_window() {
        use crate::layout::{Direction, Node};
        let tab = |layout: Value| json!({"layout": layout, "active": 1, "zoomed": false});
        let workspace = |tabs: Vec<Value>| json!({"path": null, "tabs": tabs, "current": 0});
        let split = json!(Node::Split {
            id: 9,
            direction: Direction::Right,
            children: vec![Node::Pane(2), Node::Pane(3)],
            sizes: Vec::new(),
        });
        let layout = json!({"workspaces": [workspace(vec![tab(json!({"Pane": 1}))])], "active": 0,
            "windows": [{"workspaces": [workspace(vec![tab(split)])], "active": 0}]});
        assert_eq!(
            super::tab_of(&layout.to_string(), 3).map_err(|f| f.message),
            Ok(vec![2, 3])
        );
        assert_eq!(
            super::tab_of(&layout.to_string(), 1).map_err(|f| f.message),
            Ok(vec![1])
        );
        assert!(super::tab_of(&layout.to_string(), 7).is_err());
    }

    #[test]
    fn a_terminal_of_the_daemon_is_told_with_its_lines_and_place() {
        let path = std::env::temp_dir().join(format!("orcxide-terms-{}", std::process::id()));
        std::fs::create_dir_all(&path).expect("directory");
        let path = path.canonicalize().expect("path");
        let directory = RuntimeDirectory::new(path.join("run"));
        let places = Places {
            registry: path.join("registry.json"),
            worktrees: path.join("worktrees"),
        };
        let served = directory.clone();
        let daemon = thread::spawn(move || orcxide_daemon::serve(&served, places));
        let deadline = Instant::now() + Duration::from_secs(10);
        let client = loop {
            match Client::connect(&directory) {
                Ok(client) => break client,
                Err(ConnectError::Absent(_)) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        let script =
            "seq 1 60; printf '\\033]0;counter\\007'; echo $ORCXIDE_TERMINAL_HANDLE; read x";
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("sh".to_owned(), vec!["-c".to_owned(), script.to_owned()])),
            working_directory: Some(path.clone()),
        };
        let (_terminal, id) = client.spawn(options, None, SIZE).expect("spawn");
        let found = loop {
            let found = terminals(&client).expect("list").remove(0);
            if found.title.as_deref() == Some("counter")
                && lines(&client, id, true).expect("lines").last() == Some(&handle(id))
            {
                break found;
            }
            assert!(Instant::now() < deadline, "the program said nothing");
            thread::sleep(Duration::from_millis(20));
        };
        assert!(inside(&found, &path));
        assert_eq!(record(&client, &found)["preview"], handle(id));
        // The first lines have left the screen but are retained.
        assert_eq!(lines(&client, id, false).expect("lines")[0], "1");
        assert_ne!(lines(&client, id, true).expect("lines")[0], "1");
        assert_eq!(number(&handle(id)), Some(id));

        a_command_waits_for_the_prompt(&client, &path);
        the_window_is_asked(&client, &path, id);
        a_new_terminal_is_given_a_tab(&path);
        let closing = [found];
        let call = super::super::test_call("terminal close", &path, &[]);
        let refused = stop(&client, &call, &closing)
            .map(drop)
            .expect_err("refused");
        assert!(refused.message.contains("(counter)"), "{}", refused.message);
        assert!(client.sessions().expect("list").contains(&id));
        let call = super::super::test_call("terminal close", &path, &["--force"]);
        stop(&client, &call, &closing).map(drop).expect("closed");
        while client.sessions().expect("list").contains(&id) {
            assert!(Instant::now() < deadline, "not closed");
            thread::sleep(Duration::from_millis(20));
        }

        let mut stream = orcxide_protocol::connect(&directory).expect("connect");
        let stop = Frame::message(&orcxide_protocol::ClientMessage::Stop);
        orcxide_protocol::write_frame(&mut stream, &stop).expect("stop");
        daemon.join().expect("thread").expect("serve");
        let _ = std::fs::remove_dir_all(&path);
    }

    /// A command that is typed before the shell reads it is echoed ahead of the prompt, and a line editor shows it
    /// again behind it. The stand-in for the shell is a script, which reads no settings and keeps no history.
    fn a_command_waits_for_the_prompt(client: &Client, path: &Path) {
        let script = "sleep 0.3; printf 'ready$ '; read -r line; echo \"ran: $line\"; read -r line";
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("sh".to_owned(), vec!["-c".to_owned(), script.to_owned()])),
            working_directory: Some(path.to_owned()),
        };
        let ((session, _events), id) = client.spawn(options, None, SIZE).expect("spawn");
        enter(&session, "once");
        let deadline = Instant::now() + Duration::from_secs(20);
        let text = loop {
            let text = session.retained_text();
            if text.contains("ran: once") {
                break text;
            }
            assert!(Instant::now() < deadline, "not run: {text:?}");
            thread::sleep(Duration::from_millis(20));
        };
        assert!(text.starts_with("ready$ once\n"), "{text:?}");
        session.input(&b"\r"[..]);
        while client.sessions().expect("list").contains(&id) {
            assert!(Instant::now() < deadline, "not ended");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn a_new_terminal_is_given_a_tab(path: &Path) {
        let socket = path.join("tabs.sock");
        let words = ["--title", "RUNNER", "--focus"];
        let call = super::super::test_call("terminal create", path, &words);
        let none = created(Some(&socket), &call, 7, path, None);
        assert_eq!(none.result["terminal"]["surface"], "background");
        assert!(none.text.contains("No window is open"), "{}", none.text);
        let listener = crate::requests::listen(&socket).expect("listen");
        let made = created(Some(&socket), &call, 7, path, None);
        assert_eq!(made.result["terminal"]["surface"], "visible");
        assert_eq!(
            crate::requests::take(&listener),
            [Asked::Tab {
                session: 7,
                workspace: None,
                title: Some("RUNNER".to_owned()),
                focus: true
            }]
        );
        drop(listener);
        let _ = std::fs::remove_file(&socket);
    }

    fn the_window_is_asked(client: &Client, path: &Path, id: u64) {
        let socket = path.join("window.sock");
        let name = handle(id);
        let call = |command: &str, words: &[&str]| {
            let words = [&["--terminal", &name][..], words].concat();
            super::super::test_call(command, path, &words)
        };
        let split_call = call("terminal split", &["--direction", "vertical"]);
        let before = terminals(client).expect("list").len();
        assert!(split(client, Some(&socket), &split_call).is_err());
        assert_eq!(terminals(client).expect("list").len(), before);

        let listener = crate::requests::listen(&socket).expect("listen");
        let shown = switch(client, Some(&socket), &call("terminal switch", &[])).expect("switch");
        assert_eq!(shown.result["focus"]["navigated"], false);
        let words = ["--title", "RUNNER"];
        let unforced = rename(client, Some(&socket), &call("terminal rename", &words));
        assert!(unforced.is_err());
        let words = ["--title", "RUNNER", "--force"];
        rename(client, Some(&socket), &call("terminal rename", &words)).expect("renamed");
        let made = split(client, Some(&socket), &split_call).expect("split");
        let new = number(made.result["split"]["handle"].as_str().expect("handle"));
        assert_eq!(
            crate::requests::take(&listener),
            [
                Asked::Show(id),
                Asked::Rename {
                    session: id,
                    title: "RUNNER".to_owned()
                },
                Asked::Split {
                    beside: id,
                    below: false,
                    session: new.expect("number")
                },
            ]
        );
        close_session(
            client,
            &super::super::test_call("terminal close", path, &["--force"]),
            new.expect("number"),
        )
        .expect("closed");
    }
}
