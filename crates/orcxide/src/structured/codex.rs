// How Codex is driven over its app server follows Orca (https://github.com/stablyai/orca), commit ff0a65441080:
//   src/main/codex/app-server/codex-app-server-handshake.ts
//   src/main/codex/structured/launch/codex-structured-launch-args.ts
//   src/main/codex/structured/turns/codex-structured-turn-start.ts
//   src/main/codex/structured/turns/codex-structured-turn-steer.ts
//   src/main/codex/structured/turns/codex-structured-message-options.ts
//   src/main/codex/structured/prompts/codex-structured-prompt-replies.ts
//   src/main/codex/structured/prompts/codex-mcp-tool-approval.ts
//   src/main/codex/structured/prompts/codex-server-request-disposition.ts
//   src/main/codex/structured/catalog/codex-structured-model-catalog.ts
//   src/shared/agent-launch/permissions/codex-permission-policy.ts
//   src/main/codex/structured/threads/codex-structured-thread-goal.ts (at 219953a35e)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Codex without a terminal: `codex app-server`, which speaks JSON-RPC, a message to a line. A conversation is a
//! thread and each answer a turn of it; words that come during a turn steer it. Codex writes the thread down in its
//! rollout, which the chat view reads.

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::io;
use std::path::PathBuf;
use std::time::Instant;

use super::compaction;
use serde_json::{Value, json};

use super::context::Report;
use super::form;
use super::goal::{Change, Goal};
use super::live::{Activity, Live, Retry};
use super::live::{Block, Model};
use super::mcp;
use super::session::{Answered, Ask, Asked, Core, Order, Protocol, Reply, servers_note};
use crate::i18n::{tr, trf};
use crate::outcome::Outcome;

/// The most characters of an objective, as Codex takes.
const OBJECTIVE: usize = 4000;
const NO_GOAL: &str =
    "Codex has no goal to change in this chat. Set one with /goal followed by the objective.";

/// The permission modes of a chat, by the names orcxide gives them.
pub const MODES: [&str; 3] = [ASK, AUTO, FULL_ACCESS];
pub const ASK: &str = "ask";
pub const AUTO: &str = "auto";
pub const FULL_ACCESS: &str = "full-access";

/// The options of the command line that the app server takes; `true` for those that have a value.
const KEPT: [(&str, bool); 10] = [
    ("-c", true),
    ("--config", true),
    ("--enable", true),
    ("--disable", true),
    ("-m", true),
    ("--model", true),
    ("--local-provider", true),
    ("--search", false),
    ("--oss", false),
    ("--no-daemon", false),
];

/// Settings that say what Codex may do, which are told to the thread instead.
const PERMISSIONS: [&str; 6] = [
    "approval_policy",
    "approvals_reviewer",
    "sandbox_mode",
    "sandbox_workspace_write",
    "default_permissions",
    "permissions",
];

/// The arguments of `codex app-server` that stand for those of a `codex` in a terminal.
pub fn arguments(command: &[String]) -> Vec<String> {
    let mut kept = Vec::new();
    let mut words = command.iter();
    while let Some(word) = words.next() {
        let (name, joined) = word
            .split_once('=')
            .filter(|(name, _)| name.starts_with("--"))
            .map_or((word.as_str(), None), |(name, value)| (name, Some(value)));
        let Some(&(_, valued)) = KEPT.iter().find(|(kept, _)| *kept == name) else {
            continue;
        };
        if !valued {
            kept.push(word.clone());
            continue;
        }
        let value = match joined {
            Some(value) => value.to_owned(),
            None => match words.next() {
                Some(value) => value.clone(),
                None => break,
            },
        };
        let key = value.split(['=', '.']).next().unwrap_or_default().trim();
        if matches!(name, "-c" | "--config") && PERMISSIONS.contains(&key) {
            continue;
        }
        kept.push(name.to_owned());
        kept.push(value);
    }
    kept.push("app-server".to_owned());
    kept
}

/// Take out of `arguments` the setting that has Codex read the preamble in `file` itself.
pub fn without_preamble_setting(arguments: &mut Vec<String>, file: &str) {
    let named =
        |value: &String| value.starts_with("developer_instructions=") && value.contains(file);
    if let Some(at) = arguments
        .windows(2)
        .position(|two| two[0] == "-c" && named(&two[1]))
    {
        arguments.drain(at..at + 2);
    }
}

/// The permission mode that the flags of the command line ask for; none when they leave it to the configuration.
pub fn mode_of(command: &[String]) -> Option<&'static str> {
    let has = |flag: &str| command.iter().any(|word| word == flag);
    let pair = |flag: &str, value: &str| {
        command
            .windows(2)
            .any(|two| two[0] == flag && two[1] == value)
    };
    if has("--dangerously-bypass-approvals-and-sandbox") || has("--yolo") {
        Some(FULL_ACCESS)
    } else if has("--approve-for-me") || has("--full-auto") {
        Some(AUTO)
    } else if pair("-a", "on-request") && pair("-s", "read-only") {
        Some(ASK)
    } else {
        None
    }
}

/// Approval policy, reviewer and sandbox of a mode: by name for a thread, and by type for a turn.
fn policy(
    mode: &str,
) -> (
    &'static str,
    Option<&'static str>,
    &'static str,
    &'static str,
) {
    match mode {
        FULL_ACCESS => ("never", None, "danger-full-access", "dangerFullAccess"),
        AUTO => (
            "on-request",
            Some("auto_review"),
            "workspace-write",
            "workspaceWrite",
        ),
        _ => ("on-request", Some("user"), "read-only", "readOnly"),
    }
}

/// What a request that waits for its answer was.
enum Sent {
    Initialize,
    /// The configuration, read to see whether the user has a limit of their own.
    Compaction,
    Thread,
    Models,
    /// The goal of the thread is asked for.
    GoalRead,
    /// The goal of the thread is changed.
    GoalChange,
    TurnStart,
    Steer(String, Vec<PathBuf>),
    /// The configuration, read before the servers are listed; `true` to print the list too.
    McpConfig(bool),
    /// A page of the servers, with the configuration and the pages before.
    McpList {
        config: Value,
        rows: Vec<Value>,
        pages: u8,
        print: bool,
    },
    /// An order about a server.
    Mcp(mcp::Order),
    Other,
}

#[derive(Default)]
// What the protocol has told is kept by these, each on its own.
#[allow(clippy::struct_excessive_bools)]
pub struct Codex {
    /// The conversation to go on with.
    resume: Option<String>,
    /// The turn that the chat is forked after, instead of going on with the thread.
    pub fork: Option<String>,
    /// The mode that the flags ask for.
    flags: Option<&'static str>,
    sent: HashMap<u64, Sent>,
    next: u64,
    thread: Option<String>,
    /// The turn that runs, once Codex has named it.
    turn: Option<String>,
    /// A turn was asked for and has no name yet.
    starting: bool,
    /// The turn is to be stopped as soon as it has a name.
    stopping: bool,
    /// Words that wait for the thread or the turn to have a name.
    waiting: VecDeque<(String, Vec<PathBuf>)>,
    /// The model that the thread was opened with.
    model: String,
    plan: bool,
    /// Plan mode was told once, so that leaving it has to be told too.
    planned: bool,
    /// The place in the live blocks of each item that is coming.
    blocks: HashMap<String, usize>,
    /// The files of each change that was begun, which its request for approval does not name.
    changes: HashMap<String, Vec<Value>>,
    prompt: Option<String>,
    /// The thread is to prepare summaries of its context while it works, where Codex can.
    pub background_compaction: bool,
    /// What the thread is configured with for that.
    compaction: Option<Value>,
    /// What the thread is told beside its configuration: the preamble of a bot.
    pub instructions: Option<String>,
    servers: mcp::Watch,
}

/// The most pages of servers that are read.
const PAGES: u8 = 20;
/// How long Codex listens for a sign-in, in seconds.
const SIGN_IN: u16 = 300;

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn input_of(words: &str, pictures: &[PathBuf]) -> Vec<Value> {
    let pictures = pictures
        .iter()
        .map(|path| json!({"type": "localImage", "path": path}));
    let words = (!words.is_empty()).then(|| json!({"type": "text", "text": words}));
    pictures.chain(words).collect()
}

impl Codex {
    pub fn new(
        resume: Option<String>,
        flags: Option<&'static str>,
        prompt: Option<String>,
    ) -> Self {
        Self {
            resume,
            fork: None,
            flags,
            prompt,
            ..Self::default()
        }
    }

    fn request(
        &mut self,
        core: &mut Core,
        sent: Sent,
        method: &str,
        params: &Value,
    ) -> io::Result<()> {
        self.next += 1;
        self.sent.insert(self.next, sent);
        core.tell(&json!({"id": self.next, "method": method, "params": params}))
    }

    fn read_servers(&mut self, core: &mut Core, print: bool) -> io::Result<()> {
        let params = json!({"includeLayers": true, "cwd": core.start.directory});
        self.request(core, Sent::McpConfig(print), "config/read", &params)
    }

    fn list_servers(
        &mut self,
        core: &mut Core,
        cursor: Option<&str>,
        sent: Sent,
    ) -> io::Result<()> {
        let mut params = json!({"detail": "toolsAndAuthOnly"});
        if let Some(thread) = &self.thread {
            params["threadId"] = thread.as_str().into();
        }
        if let Some(cursor) = cursor {
            params["cursor"] = cursor.into();
        }
        self.request(core, sent, "mcpServerStatus/list", &params)
    }

    fn order_server(&mut self, core: &mut Core, order: mcp::Order) -> io::Result<()> {
        if order == mcp::Order::Status {
            return self.read_servers(core, false);
        }
        if order == mcp::Order::Dismiss {
            core.change(true, |live| {
                live.mcp.sign_in = None;
                live.mcp.failure = None;
            });
            return Ok(());
        }
        // One at a time.
        if core.live().mcp.pending.is_some() {
            return Ok(());
        }
        let server = order.server().unwrap_or_default().to_owned();
        let (method, params) = match &order {
            mcp::Order::Status | mcp::Order::Dismiss => return Ok(()),
            mcp::Order::SignIn { .. } => {
                let mut params = json!({"name": server, "timeoutSecs": SIGN_IN});
                if let Some(thread) = &self.thread {
                    params["threadId"] = thread.as_str().into();
                }
                ("mcpServer/oauth/login", params)
            }
            mcp::Order::Reconnect { .. } => ("config/mcpServer/reload", Value::Null),
            mcp::Order::Toggle { enabled, .. } => {
                // The key path takes the name as one bare key.
                if !mcp::toml_key(&server) {
                    return Ok(());
                }
                let edit = json!({
                    "keyPath": format!("mcp_servers.{server}.enabled"),
                    "value": enabled,
                    "mergeStrategy": "upsert",
                });
                (
                    "config/batchWrite",
                    json!({"edits": [edit], "reloadUserConfig": true}),
                )
            }
        };
        core.change(true, |live| {
            live.mcp.pending = Some(order.clone());
            live.mcp.failure = None;
        });
        self.request(core, Sent::Mcp(order), method, &params)
    }

    /// The answer to an order about a server; where it ended up is read after it.
    fn ordered(&mut self, core: &mut Core, order: &mcp::Order, message: &Value) -> io::Result<()> {
        let server = order.server().unwrap_or_default().to_owned();
        let failed = message
            .get("error")
            .map(|error| mcp::failure_words(text(error, "message")));
        let url = message
            .pointer("/result/authorizationUrl")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let sign_in =
            (matches!(order, mcp::Order::SignIn { .. }) && failed.is_none() && mcp::web_url(url))
                .then(|| mcp::SignIn {
                    server: server.clone(),
                    url: url.to_owned(),
                    callback: true,
                });
        core.change(true, |live| {
            live.mcp.pending = None;
            live.mcp.failure = failed.map(|error| (server, error));
            if sign_in.is_some() {
                live.mcp.sign_in = sign_in;
            }
        });
        self.read_servers(core, false)
    }

    /// Take a page of the servers, and ask for the next or show them all.
    fn listed_servers(
        &mut self,
        core: &mut Core,
        config: Value,
        mut rows: Vec<Value>,
        pages: u8,
        print: bool,
        result: &Value,
    ) -> io::Result<()> {
        let data = result.get("data").and_then(Value::as_array);
        rows.extend(data.into_iter().flatten().cloned());
        let next = result.get("nextCursor").and_then(Value::as_str);
        if let Some(cursor) = next.filter(|_| pages < PAGES) {
            let sent = Sent::McpList {
                config,
                rows,
                pages: pages + 1,
                print,
            };
            return self.list_servers(core, Some(cursor), sent);
        }
        let servers = mcp::codex_servers(&config, &rows, self.thread.is_some());
        if print {
            core.show(&format!("\n{}\n", servers_note(&servers)))?;
        }
        core.change(true, |live| live.mcp.listed(servers));
        Ok(())
    }

    fn respond(core: &mut Core, id: &Value, result: &Value) -> io::Result<()> {
        core.tell(&json!({"id": id, "result": result}))
    }

    fn open_thread(&mut self, core: &mut Core) -> io::Result<()> {
        let mut params = json!({"cwd": core.start.directory});
        let mode = core.saved.mode.as_deref().or(self.flags);
        if let Some(mode) = mode {
            let (approval, reviewer, sandbox, _) = policy(mode);
            params["approvalPolicy"] = approval.into();
            params["sandbox"] = sandbox.into();
            if let Some(reviewer) = reviewer {
                params["approvalsReviewer"] = reviewer.into();
            }
        }
        if let Some(model) = &core.saved.model {
            params["model"] = model.as_str().into();
        }
        if let Some(config) = &self.compaction {
            params["config"] = config.clone();
        }
        if let Some(instructions) = &self.instructions {
            params["developerInstructions"] = instructions.as_str().into();
        }
        if let Some(id) = &self.resume {
            params["threadId"] = id.as_str().into();
            params["excludeTurns"] = true.into();
        }
        let method = match (&self.resume, &self.fork) {
            (Some(_), Some(turn)) => {
                params["lastTurnId"] = turn.as_str().into();
                "thread/fork"
            }
            (Some(_), None) => "thread/resume",
            (None, _) => "thread/start",
        };
        // A new thread and a copy are threads of the user.
        if method != "thread/resume" {
            params["threadSource"] = "user".into();
        }
        self.request(core, Sent::Thread, method, &params)
    }

    fn opened(&mut self, core: &mut Core, result: &Value) -> io::Result<()> {
        let id = result
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        core.session(id)?;
        core.ready = true;
        self.thread = Some(id.to_owned());
        let goal = json!({"threadId": id});
        self.request(core, Sent::GoalRead, "thread/goal/get", &goal)?;
        text(result, "model").clone_into(&mut self.model);
        let mode = core
            .saved
            .mode
            .clone()
            .or_else(|| self.flags.map(str::to_owned));
        let model = core.saved.model.clone();
        let model = model.or_else(|| Some(self.model.clone()).filter(|m| !m.is_empty()));
        let effort = core.saved.effort.clone();
        core.change(true, |live| {
            live.mode = mode;
            live.model = model;
            live.effort = effort;
        });
        self.go_on(core)
    }

    /// Send what waited, once it can be sent.
    fn go_on(&mut self, core: &mut Core) -> io::Result<()> {
        while self.thread.is_some() && !self.starting {
            let Some((words, pictures)) = self.waiting.pop_front() else {
                break;
            };
            self.dispatch(core, words, pictures)?;
        }
        Ok(())
    }

    fn dispatch(
        &mut self,
        core: &mut Core,
        words: String,
        pictures: Vec<PathBuf>,
    ) -> io::Result<()> {
        let Some(thread) = self.thread.clone() else {
            self.waiting.push_back((words, pictures));
            return Ok(());
        };
        core.turn_begins(&words)?;
        let input = input_of(&words, &pictures);
        if let Some(turn) = &self.turn {
            let params = json!({"threadId": thread, "expectedTurnId": turn, "input": input});
            return self.request(core, Sent::Steer(words, pictures), "turn/steer", &params);
        }
        let mut params = json!({"threadId": thread, "input": input});
        // What was chosen here; what was not stays as the thread has it.
        if let Some(mode) = &core.saved.mode {
            let (approval, reviewer, _, sandbox) = policy(mode);
            params["approvalPolicy"] = approval.into();
            params["sandboxPolicy"] = json!({"type": sandbox});
            if let Some(reviewer) = reviewer {
                params["approvalsReviewer"] = reviewer.into();
            }
        }
        if let Some(model) = &core.saved.model {
            params["model"] = model.as_str().into();
        }
        if let Some(effort) = &core.saved.effort {
            params["effort"] = effort.as_str().into();
        }
        if self.plan || self.planned {
            let model = core.saved.model.as_ref().unwrap_or(&self.model);
            params["collaborationMode"] = json!({
                "mode": if self.plan { "plan" } else { "default" },
                "settings": {
                    "model": model,
                    "reasoning_effort": core.saved.effort,
                    "developer_instructions": null,
                },
            });
            self.planned = true;
        }
        self.starting = true;
        self.request(core, Sent::TurnStart, "turn/start", &params)
    }

    /// Take over what Codex says of the goal, and say it where it is another one or stands otherwise.
    fn goal_said(core: &mut Core, goal: Option<Goal>) -> io::Result<()> {
        let before = core.live().goal.as_ref().map(Goal::said);
        let now = goal.as_ref().map(Goal::said);
        core.goal(goal);
        if before == now {
            return Ok(());
        }
        core.note(now.unwrap_or_else(|| tr("Goal cleared").to_owned()))
    }

    /// `/goal` with nothing shows the goal; with `clear`, `pause` or `resume` it changes it; else it sets it.
    fn goal_command(&mut self, core: &mut Core, rest: &str) -> io::Result<()> {
        let rest = rest.trim();
        match rest {
            "" => {
                let said = core.live().goal.as_ref().map(Goal::said);
                core.note(said.unwrap_or_else(|| tr(NO_GOAL).to_owned()))
            }
            "clear" => self.change_goal(core, Change::Clear),
            "pause" => self.change_goal(core, Change::Pause),
            "resume" => self.change_goal(core, Change::Resume),
            objective if objective.chars().count() > OBJECTIVE => {
                core.error(tr("A goal takes at most 4000 characters."))
            }
            objective => {
                // Codex starts no work for a goal in Plan mode.
                if self.plan {
                    self.set_plan(core, false);
                }
                let thread = self.thread.clone().unwrap_or_default();
                // A new goal begins with nothing spent.
                if core.live().goal.is_some() {
                    let params = json!({"threadId": thread, "origin": "user"});
                    self.request(core, Sent::GoalChange, "thread/goal/clear", &params)?;
                }
                let params = json!({
                    "threadId": thread, "origin": "user",
                    "objective": objective, "status": "active",
                });
                self.request(core, Sent::GoalChange, "thread/goal/set", &params)
            }
        }
    }

    fn change_goal(&mut self, core: &mut Core, change: Change) -> io::Result<()> {
        let Some(thread) = self.thread.clone() else {
            return Ok(());
        };
        if core.live().goal.is_none() {
            return core.error(tr(NO_GOAL));
        }
        let mut params = json!({"threadId": thread, "origin": "user"});
        let method = match change {
            Change::Clear => "thread/goal/clear",
            Change::Pause => {
                params["status"] = "paused".into();
                "thread/goal/set"
            }
            Change::Resume => {
                params["status"] = "active".into();
                "thread/goal/set"
            }
        };
        self.request(core, Sent::GoalChange, method, &params)
    }

    fn interrupt(&mut self, core: &mut Core) -> io::Result<()> {
        let (Some(thread), Some(turn)) = (&self.thread, &self.turn) else {
            return Ok(());
        };
        let params = json!({"threadId": thread, "turnId": turn});
        self.request(core, Sent::Other, "turn/interrupt", &params)
    }

    fn set_plan(&mut self, core: &mut Core, plan: bool) {
        self.plan = plan;
        core.change(true, |live| live.plan = plan);
    }

    fn responded(&mut self, core: &mut Core, id: u64, message: &Value) -> io::Result<()> {
        let Some(sent) = self.sent.remove(&id) else {
            return Ok(());
        };
        let sent = match sent {
            Sent::Mcp(order) => return self.ordered(core, &order, message),
            sent => sent,
        };
        if let Some(error) = message.get("error") {
            let words = text(error, "message");
            return match sent {
                Sent::Initialize | Sent::Thread => core.over(words),
                Sent::TurnStart => {
                    self.starting = false;
                    core.error(words)?;
                    core.turn_over(Some(Outcome::Failure { rate_limit: false }));
                    self.go_on(core)
                }
                // The turn ended before the words reached it: they begin the next.
                Sent::Steer(words, pictures) => {
                    self.turn = None;
                    self.waiting.push_back((words, pictures));
                    self.go_on(core)
                }
                Sent::Compaction => {
                    self.compaction = Some(compaction::codex(None));
                    self.open_thread(core)
                }
                // A version without goals, or with goals turned off, has none.
                Sent::Models | Sent::GoalRead => Ok(()),
                Sent::GoalChange => core.error(words),
                Sent::McpConfig(_) | Sent::McpList { .. } | Sent::Mcp(_) | Sent::Other => {
                    core.error(words)
                }
            };
        }
        let result = message.get("result").unwrap_or(&Value::Null);
        match sent {
            Sent::Initialize => {
                core.tell(&json!({"method": "initialized"}))?;
                self.request(core, Sent::Models, "model/list", &json!({}))?;
                if self.background_compaction && compaction::codex_can(text(result, "userAgent")) {
                    let params = json!({"includeLayers": false, "cwd": core.start.directory});
                    return self.request(core, Sent::Compaction, "config/read", &params);
                }
                self.open_thread(core)
            }
            Sent::Compaction => {
                self.compaction = Some(compaction::codex(Some(result)));
                self.open_thread(core)
            }
            Sent::Thread => self.opened(core, result),
            Sent::GoalRead => {
                let goal = Goal::of_codex(&result["goal"]);
                core.goal(goal);
                Ok(())
            }
            Sent::Models => {
                let models = models_of(result);
                core.change(true, |live| live.models = models);
                Ok(())
            }
            Sent::McpConfig(print) => {
                let sent = Sent::McpList {
                    config: result.clone(),
                    rows: Vec::new(),
                    pages: 1,
                    print,
                };
                self.list_servers(core, None, sent)
            }
            Sent::McpList {
                config,
                rows,
                pages,
                print,
            } => self.listed_servers(core, config, rows, pages, print, result),
            Sent::GoalChange | Sent::TurnStart | Sent::Steer(..) | Sent::Mcp(_) | Sent::Other => {
                Ok(())
            }
        }
    }

    /// A request of Codex that it waits for.
    fn asked(&self, core: &mut Core, id: &Value, method: &str, params: &Value) -> io::Result<()> {
        let item = text(params, "itemId");
        let offered = |decision: &str| {
            let offered = params.get("availableDecisions").and_then(Value::as_array);
            offered.is_none_or(|offered| offered.iter().any(|d| d == decision))
        };
        let (kind, ask) = match method {
            "item/commandExecution/requestApproval" => (
                "decision",
                Ask::Approval {
                    tool: "Bash".to_owned(),
                    input: json!({
                        "command": text(params, "command"),
                        "description": text(params, "reason"),
                    }),
                    always: offered("acceptForSession"),
                },
            ),
            "item/fileChange/requestApproval" => (
                "decision",
                Ask::Approval {
                    tool: "apply_patch".to_owned(),
                    input: change_asked(self.changes.get(item), params),
                    // Orca does not offer it for the whole session where that would give write access to a folder.
                    always: text(params, "grantRoot").is_empty(),
                },
            ),
            "item/tool/requestUserInput" => {
                let input = json!({"questions": params.get("questions")});
                if orcxide_core::questions_of(&input).is_empty() {
                    return Self::respond(core, id, &json!({"answers": {}}));
                }
                ("answers", Ask::Question { input })
            }
            "mcpServer/elicitation/request"
                if params.pointer("/_meta/codex_approval_kind")
                    == Some(&Value::from("mcp_tool_call")) =>
            {
                let persist = params.pointer("/_meta/persist");
                let session = persist.is_some_and(|persist| {
                    persist == "session"
                        || persist
                            .as_array()
                            .is_some_and(|p| p.iter().any(|p| p == "session"))
                });
                (
                    "elicitation",
                    Ask::Approval {
                        tool: text(params, "serverName").to_owned(),
                        input: json!({"description": text(params, "message")}),
                        always: session,
                    },
                )
            }
            "mcpServer/elicitation/request" => {
                // One that can not be shown in full is told as declined.
                let Some(ask) = form::ask(text(params, "serverName"), params) else {
                    let declined = json!({"action": "decline", "content": null, "_meta": null});
                    return Self::respond(core, id, &declined);
                };
                ("form", ask)
            }
            // As Orca: more permissions are not given, and tools of the client are not there.
            "item/permissions/requestApproval" => {
                let nothing = json!({"permissions": {}, "scope": "turn", "strictAutoReview": true});
                return Self::respond(core, id, &nothing);
            }
            "item/tool/call" => {
                let failed = json!({"contentItems": [], "success": false});
                return Self::respond(core, id, &failed);
            }
            "applyPatchApproval" | "execCommandApproval" => {
                return Self::respond(core, id, &json!({"decision": "abort"}));
            }
            _ => {
                let error =
                    json!({"code": -32000, "message": "orcxide does not take this request"});
                return core.tell(&json!({"id": id, "error": error}));
            }
        };
        let id = json!({"id": id, "kind": kind});
        core.ask(Asked { id, ask })
    }

    fn delta(&mut self, core: &mut Core, params: &Value, thought: bool) -> io::Result<()> {
        core.doing(None);
        let item = text(params, "itemId").to_owned();
        let said = text(params, "delta");
        let known = self.blocks.get(&item).copied();
        let mut at = 0;
        core.change(false, |live| {
            at = known.unwrap_or(live.blocks.len());
            if known.is_none() {
                live.blocks.push(Block {
                    thought,
                    text: String::new(),
                });
            }
            if let Some(block) = live.blocks.get_mut(at) {
                block.text.push_str(said);
            }
        });
        self.blocks.insert(item, at);
        if !thought {
            core.reply.push_str(said);
            core.show(said)?;
        }
        Ok(())
    }

    fn item(&mut self, core: &mut Core, item: &Value, done: bool) -> io::Result<()> {
        let kind = text(item, "type");
        if kind == "contextCompaction" {
            core.doing((!done).then_some(Activity::Compacting));
        }
        if done {
            if kind == "agentMessage" && !text(item, "text").is_empty() {
                text(item, "text").clone_into(&mut core.last);
            }
            // The rollout has the reasoning in other words than came here.
            if kind == "reasoning"
                && let Some(&at) = self.blocks.get(text(item, "id"))
            {
                core.change(true, |live| {
                    if let Some(block) = live.blocks.get_mut(at) {
                        block.text.clear();
                    }
                });
            }
            return Ok(());
        }
        match kind {
            "commandExecution" => core.show(&format!("\n• {}\n", text(item, "command"))),
            "fileChange" => {
                let changes = item.get("changes").and_then(Value::as_array);
                let paths: Vec<&str> = changes
                    .into_iter()
                    .flatten()
                    .map(|change| text(change, "path"))
                    .collect();
                let paths = paths.join(", ");
                core.show(&format!("\n• apply_patch {paths}\n"))?;
                let changes = item.get("changes").and_then(Value::as_array);
                self.changes.insert(
                    text(item, "id").to_owned(),
                    changes.cloned().unwrap_or_default(),
                );
                Ok(())
            }
            "mcpToolCall" => core.show(&format!(
                "\n• {}.{}\n",
                text(item, "server"),
                text(item, "tool")
            )),
            _ => Ok(()),
        }
    }

    fn turn_completed(&mut self, core: &mut Core, turn: &Value) -> io::Result<()> {
        core.doing(None);
        self.turn = None;
        self.starting = false;
        self.stopping = false;
        self.blocks.clear();
        self.changes.clear();
        let outcome = match text(turn, "status") {
            "interrupted" => {
                core.change(true, |live| live.interrupted = true);
                Some(Outcome::Cancellation)
            }
            "failed" => {
                let error = turn.get("error").unwrap_or(&Value::Null);
                let words = text(error, "message");
                let words = if words.is_empty() {
                    tr("The agent reported an error.")
                } else {
                    words
                };
                core.error(words)?;
                let (kind, status) = error_kind(error);
                if kind == "unauthorized" || status == Some(401) {
                    core.signed_out();
                }
                let rate_limit = error.get("codexErrorInfo").and_then(Value::as_str)
                    == Some("usageLimitExceeded");
                Some(Outcome::Failure { rate_limit })
            }
            _ => None,
        };
        core.show("\n")?;
        if self.waiting.is_empty() {
            core.turn_over(outcome);
            return Ok(());
        }
        self.go_on(core)
    }

    fn told(&mut self, core: &mut Core, method: &str, params: &Value) -> io::Result<()> {
        // What the threads of helpers say is in their own rollouts.
        let of_other = params
            .get("threadId")
            .and_then(Value::as_str)
            .is_some_and(|id| Some(id) != self.thread.as_deref());
        if of_other {
            return Ok(());
        }
        match method {
            "thread/goal/updated" => Self::goal_said(core, Goal::of_codex(&params["goal"])),
            "thread/goal/cleared" => Self::goal_said(core, None),
            "turn/started" => {
                let id = params.pointer("/turn/id").and_then(Value::as_str);
                self.turn = id.map(str::to_owned);
                self.starting = false;
                core.woken();
                if std::mem::take(&mut self.stopping) {
                    return self.interrupt(core);
                }
                self.go_on(core)
            }
            "turn/completed" => {
                self.turn_completed(core, params.get("turn").unwrap_or(&Value::Null))
            }
            "thread/tokenUsage/updated" => {
                if let Some(report) = Report::of_codex(params) {
                    core.change(false, |live| live.context = Some(report));
                }
                Ok(())
            }
            "item/agentMessage/delta" | "item/plan/delta" => self.delta(core, params, false),
            "warning" | "guardianWarning" | "configWarning" | "deprecationNotice"
            | "model/rerouted" => {
                let Some(words) = notice_of(core.live(), method, params) else {
                    return Ok(());
                };
                core.show(&format!("\n{words}\n"))?;
                core.change(true, |live| live.notices.push(words));
                Ok(())
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                self.delta(core, params, true)
            }
            "item/started" => self.item(core, params.get("item").unwrap_or(&Value::Null), false),
            "item/completed" => self.item(core, params.get("item").unwrap_or(&Value::Null), true),
            "error" if params.get("willRetry") == Some(&Value::Bool(true)) => {
                let error = params.get("error").unwrap_or(&Value::Null);
                let words = text(error, "message").to_owned();
                core.show(&format!("\n{words}\n"))?;
                core.doing(Some(Activity::Retrying(retry_of(error))));
                // One row for the turn, which says the last of the retries.
                core.change(true, |live| {
                    let new_run = live.retries.is_empty();
                    live.retrying(words, new_run);
                });
                Ok(())
            }
            "serverRequest/resolved" => {
                let id = params.get("requestId").cloned().unwrap_or_default();
                core.withdraw(|asked| asked["id"] == id)
            }
            _ => Ok(()),
        }
    }
}

fn models_of(result: &Value) -> Vec<Model> {
    let listed = result.get("data").and_then(Value::as_array);
    listed
        .into_iter()
        .flatten()
        .filter(|model| model.get("hidden") != Some(&Value::Bool(true)))
        .filter_map(|model| {
            let id = [text(model, "model"), text(model, "id")]
                .into_iter()
                .find(|id| !id.is_empty())?;
            let name = Some(text(model, "displayName")).filter(|name| !name.is_empty());
            let default_effort =
                Some(text(model, "defaultReasoningEffort")).filter(|effort| !effort.is_empty());
            let efforts = model
                .get("supportedReasoningEfforts")
                .and_then(Value::as_array);
            let efforts = efforts
                .into_iter()
                .flatten()
                .map(|effort| text(effort, "reasoningEffort").to_owned())
                .filter(|effort| !effort.is_empty())
                .collect();
            Some(Model {
                id: id.to_owned(),
                name: name.unwrap_or(id).to_owned(),
                efforts,
                ultracode: false,
                default_effort: default_effort.map(str::to_owned),
                resolved: String::new(),
                default: model.get("isDefault") == Some(&Value::Bool(true)),
            })
        })
        .collect()
}

/// The answers as Codex takes them: by the id of each question.
fn answers_of(input: &Value, answers: &[Answered]) -> Value {
    let questions = orcxide_core::questions_of(input);
    let listed = input["questions"].as_array();
    let ids = listed.into_iter().flatten().map(|q| text(q, "id"));
    let given: serde_json::Map<String, Value> = ids
        .zip(&questions)
        .zip(answers)
        .map(|((id, question), answer)| {
            let chosen = answer.chosen.iter();
            let mut said: Vec<&str> = chosen
                .filter_map(|&at| Some(question.choices.get(at)?.0.as_str()))
                .collect();
            let other = answer.other.trim();
            if !other.is_empty() {
                if !question.several {
                    said.clear();
                }
                said.push(other);
            }
            (id.to_owned(), json!({"answers": said}))
        })
        .collect();
    json!({"answers": given})
}

impl Protocol for Codex {
    fn begin(&mut self, core: &mut Core) -> io::Result<()> {
        let params = json!({
            "clientInfo": {"name": "orcxide", "title": "orcxide", "version": env!("CARGO_PKG_VERSION")},
            "capabilities": {
                "experimentalApi": true,
                "requestAttestation": false,
                "mcpServerOpenaiFormElicitation": false,
            },
        });
        self.request(core, Sent::Initialize, "initialize", &params)?;
        let words = tr("Ready. Type a message and press Enter; Escape stops a turn.");
        core.show(&format!("{words}\n"))?;
        if let Some(prompt) = self.prompt.take() {
            core.show(&format!("> {prompt}\n"))?;
            let told = core.told(&prompt);
            self.send(core, told, Vec::new())?;
        }
        Ok(())
    }

    fn send(&mut self, core: &mut Core, words: String, pictures: Vec<PathBuf>) -> io::Result<()> {
        if self.thread.is_some() && !self.starting {
            return self.dispatch(core, words, pictures);
        }
        // Said at once, so that the tab works; sent when it can be.
        core.woken();
        self.waiting.push_back((words, pictures));
        Ok(())
    }

    fn command(&mut self, core: &mut Core, name: &str, rest: &str) -> io::Result<bool> {
        match (name, rest) {
            ("model", model) if !model.is_empty() => {
                core.pick(Some(model), None);
                core.run_model(model);
            }
            ("effort", effort) if !effort.is_empty() => {
                core.pick(None, Some(effort));
                core.set(|saved| saved.effort = Some(effort.to_owned()));
            }
            ("permissions", mode) if MODES.contains(&mode) => {
                core.set(|saved| saved.mode = Some(mode.to_owned()));
                self.set_plan(core, false);
            }
            ("plan", prompt) => {
                self.set_plan(core, true);
                if !prompt.is_empty() {
                    let told = core.told(prompt);
                    self.send(core, told, Vec::new())?;
                }
            }
            ("default", "") => self.set_plan(core, false),
            ("mcp", "") => self.read_servers(core, true)?,
            ("goal", rest) if self.thread.is_some() => self.goal_command(core, rest)?,
            ("clear" | "new", "") if self.turn.is_none() && !self.starting => {
                self.thread = None;
                self.resume = None;
                self.fork = None;
                core.new_conversation();
                self.open_thread(core)?;
            }
            ("compact", "") if self.turn.is_none() && !self.starting => {
                if let Some(thread) = self.thread.clone() {
                    let params = json!({"threadId": thread});
                    self.request(core, Sent::Other, "thread/compact/start", &params)?;
                }
            }
            // As words they would join the running turn.
            ("clear" | "new" | "compact", "") => core.error(tr(
                "Wait for pending work and messages to finish before using this command.",
            ))?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn stop(&mut self, core: &mut Core) -> io::Result<()> {
        self.waiting.clear();
        core.forget_asked();
        if self.turn.is_some() {
            self.interrupt(core)
        } else {
            self.stopping = self.starting;
            if !self.starting {
                core.turn_over(Some(Outcome::Cancellation));
            }
            Ok(())
        }
    }

    fn order(&mut self, core: &mut Core, order: Order) -> io::Result<()> {
        match order {
            Order::Mcp(order) => self.order_server(core, order),
            Order::Goal(change) => self.change_goal(core, change),
            // Its app server has nothing that stops one of them; the others are taken before.
            Order::StopTask(_) | Order::Turn(_) | Order::Dismiss | Order::Decline(_) => Ok(()),
        }
    }

    fn tick(&mut self, core: &mut Core) -> io::Result<()> {
        if self.servers.due(&core.live().mcp, Instant::now()) {
            self.read_servers(core, false)?;
        }
        Ok(())
    }

    fn answer(&mut self, core: &mut Core, asked: Asked, reply: Reply) -> io::Result<()> {
        let id = &asked.id["id"];
        // Codex takes no words with a refusal: they are its next message.
        let instead = match &reply {
            Reply::DenyWith(words) => Some(words.clone()),
            _ => None,
        };
        if asked.id["kind"] == "form" {
            return match form::answer(&asked.ask, &reply) {
                Ok((action, content)) => {
                    let response = json!({"action": action, "content": content, "_meta": null});
                    Self::respond(core, id, &response)
                }
                Err(why) => core.ask_again(asked, &why),
            };
        }
        let result = match (&asked.ask, reply) {
            (Ask::Question { input }, Reply::Answers(answers)) => answers_of(input, &answers),
            (Ask::Question { .. }, _) => json!({"answers": {}}),
            (Ask::Approval { .. }, reply) if asked.id["kind"] == "elicitation" => match reply {
                Reply::Allow => json!({"action": "accept", "content": null, "_meta": null}),
                Reply::Always => {
                    json!({"action": "accept", "content": null, "_meta": {"persist": "session"}})
                }
                _ => json!({
                    "action": "cancel",
                    "content": null,
                    "_meta": {"codex_approval_cancellation_reason": "user"},
                }),
            },
            (Ask::Approval { .. }, reply) => json!({"decision": match reply {
                Reply::Allow => "accept",
                Reply::Always => "acceptForSession",
                _ => "decline",
            }}),
        };
        Self::respond(core, id, &result)?;
        if let Some(words) = instead {
            self.send(core, words, Vec::new())?;
        }
        Ok(())
    }

    fn heard(&mut self, core: &mut Core, message: &Value) -> io::Result<()> {
        let params = message.get("params").unwrap_or(&Value::Null);
        match (
            message.get("method").and_then(Value::as_str),
            message.get("id"),
        ) {
            (Some(method), Some(id)) => self.asked(core, id, method, params),
            (Some(method), None) => self.told(core, method, params),
            (None, Some(id)) => id
                .as_u64()
                .map_or(Ok(()), |id| self.responded(core, id, message)),
            (None, None) => Ok(()),
        }
    }
}

/// What a notification that warns or tells of something says in the chat, in Orca's words.
fn notice_of(live: &Live, method: &str, params: &Value) -> Option<String> {
    let said = |name| Some(text(params, name).trim()).filter(|words| !words.is_empty());
    match method {
        "model/rerouted" => {
            let (from, to) = said("fromModel").zip(said("toModel"))?;
            let name = |id: &str| {
                let model = live.models.iter().find(|model| model.id == id);
                model.map_or_else(|| id.to_owned(), |model| model.name.clone())
            };
            (from != to).then(|| trf("Codex switched models: {} → {}.", &[&name(from), &name(to)]))
        }
        // The automatic review says its refusals with the call that was refused.
        "guardianWarning" => said("message")
            .filter(|words| !words.starts_with("Automatic approval review denied ("))
            .map(str::to_owned),
        _ => {
            let parts: Vec<&str> = [said("summary"), said("details")]
                .into_iter()
                .flatten()
                .collect();
            if parts.is_empty() {
                said("message").map(str::to_owned)
            } else {
                Some(parts.join("\n\n"))
            }
        }
    }
}

/// What the card of a file change is given: the changes as a patch, which is shown as a diff, and why they are asked
/// for and what they would open for writing.
fn change_asked(changes: Option<&Vec<Value>>, params: &Value) -> Value {
    let mut patch = String::new();
    for change in changes.into_iter().flatten() {
        let (file, diff) = (text(change, "path"), text(change, "diff"));
        // A change of a whole file comes as its content, one of a part as the hunks of a diff.
        let (head, sign) = match change.pointer("/kind/type").and_then(Value::as_str) {
            Some("add") => ("Add", "+"),
            Some("delete") => ("Delete", "-"),
            _ => ("Update", ""),
        };
        let _ = writeln!(patch, "*** {head} File: {file}");
        for line in diff.lines() {
            let _ = writeln!(patch, "{sign}{line}");
        }
    }
    let root = text(params, "grantRoot");
    let root = (!root.is_empty()).then(|| trf("Write access: {}", &[root]));
    let reason = Some(text(params, "reason").to_owned()).filter(|reason| !reason.is_empty());
    let why: Vec<String> = reason.into_iter().chain(root).collect();
    json!({"command": patch, "description": why.join("\n")})
}

/// The kind of an error, a word or an object named by it that may hold the HTTP status.
fn error_kind(error: &Value) -> (&str, Option<u64>) {
    let info = &error["codexErrorInfo"];
    info.as_str().map_or_else(
        || {
            let one = info.as_object().and_then(|object| object.iter().next());
            one.map_or(("", None), |(code, held)| {
                (code.as_str(), held["httpStatusCode"].as_u64())
            })
        },
        |code| (code, None),
    )
}

/// The request that is retried, from the error that says so.
fn retry_of(error: &Value) -> Retry {
    let (code, status) = error_kind(error);
    let unreached = matches!(
        code,
        "httpConnectionFailed" | "responseStreamConnectionFailed" | "responseStreamDisconnected"
    );
    // `Reconnecting... 2/5` says which try it is.
    let tries = text(error, "message")
        .rsplit_once(' ')
        .and_then(|(_, ratio)| ratio.split_once('/'))
        .and_then(|(attempt, most)| Some((attempt.parse().ok()?, most.parse().ok()?)));
    Retry {
        attempt: tries.map(|(attempt, _)| attempt),
        most: tries.map(|(_, most)| most),
        ..Retry::of(status, code, unreached)
    }
}
