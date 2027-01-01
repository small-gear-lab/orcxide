// How Claude Code is driven over its stream of JSON follows Orca (https://github.com/stablyai/orca), commit
// ff0a65441080:
//   src/main/claude/claude-stream-json-connection.ts
//   src/main/claude/structured/launch/claude-structured-launch-resolution.ts
//   src/main/claude/structured/launch/claude-structured-launch-args.ts
//   src/main/claude/structured/permissions/claude-structured-inbound-control.ts
//   src/main/claude/structured/journal/claude-structured-prompt-replies.ts
//   src/main/claude/structured/journal/claude-api-retry-row.ts
//   src/shared/agent-session/failures/agent-session-failure-words.ts
//   src/main/claude/structured/dispatch/claude-structured-dispatch.ts (at 219953a35e)
//   src/main/claude/structured/journal/claude-thread-goal.ts (at 219953a35e)
//   src/main/claude/child-work/claude-child-work-evidence.ts (at 219953a35e)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Claude Code without a terminal: `claude -p --input-format stream-json --output-format stream-json`. Messages go
//! in as lines of JSON; what comes out are its messages, the pieces of a reply as it is written, and requests that it
//! waits for an answer to. It writes the conversation down itself, which the chat view reads.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::context::Report;
use super::form;
use super::goal::{self, Change, Goal};
use super::live::{Activity, Block, Model, Retry};
use super::mcp;
use super::session::{Answered, Ask, Asked, Core, Order, Protocol, Reply, servers_note};
use super::skills::Skills;
use super::workflow::Workflow;
use crate::i18n::{tr, trf};
use crate::outcome::Outcome;

/// The flags of a run that speaks the stream of JSON and asks over it what it may do.
pub const FLAGS: [&str; 10] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--replay-user-messages",
    "--permission-prompt-tool",
    "stdio",
];

/// Says whether Claude Code has its tool that publishes to claude.ai.
pub const ARTIFACT: &str = "CLAUDE_CODE_ARTIFACT";

/// Set for the run: it says when a turn runs and when it is at rest.
pub const STATE_EVENTS: (&str, &str) = ("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1");

/// The level of effort that turns Ultracode on.
const ULTRACODE: &str = "ultracode";

/// Take over the models and commands that Claude Code lists when it starts.
fn listed(core: &mut Core, response: Option<&Value>, keeps_level: bool, skills: &mut Skills) {
    let rows = |key| {
        let rows = response.and_then(|response| response.get(key));
        rows.and_then(Value::as_array).into_iter().flatten()
    };
    let models: Vec<Model> = rows("models")
        .filter(|row| row.get("disabled") != Some(&Value::Bool(true)))
        .filter(|row| !text(row, "value").is_empty())
        .map(|row| {
            let levels = row.get("supportedEffortLevels").and_then(Value::as_array);
            let mut efforts: Vec<String> = levels
                .into_iter()
                .flatten()
                .filter_map(|level| level.as_str().map(str::to_owned))
                .collect();
            // Where Ultracode keeps the level, it is a setting of its own; before, it was one more level.
            let ultracode = efforts.iter().any(|level| level == "xhigh");
            if ultracode && !keeps_level {
                efforts.push(ULTRACODE.to_owned());
            }
            let name = text(row, "displayName");
            let id = text(row, "value").to_owned();
            Model {
                name: if name.is_empty() {
                    id.clone()
                } else {
                    name.to_owned()
                },
                id,
                efforts,
                ultracode: ultracode && keeps_level,
                default_effort: None,
                resolved: text(row, "resolvedModel").to_owned(),
                default: text(row, "value") == "default",
            }
        })
        .collect();
    let commands: Vec<(String, String)> = rows("commands")
        .filter(|row| !text(row, "name").is_empty())
        .map(|row| {
            let name = text(row, "name").trim_start_matches('/');
            (name.to_owned(), text(row, "description").to_owned())
        })
        .collect();
    core.change(true, |live| live.models = models);
    skills.commands(core, commands);
}

/// The permission modes of Claude Code.
const MODES: [&str; 5] = ["default", "acceptEdits", "plan", "auto", BYPASS];
const BYPASS: &str = "bypassPermissions";

/// What the control request was that waits for its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sent {
    Initialize,
    Interrupt,
    Model(String),
    Effort(String),
    Ultracode(bool),
    Mode(String),
    Fast(bool),
    /// The list of the servers; `true` to print it too.
    Servers(bool),
    /// An order about a server.
    Server(mcp::Order),
    /// The settings, for what may be done with the skills of servers.
    Settings,
    /// A background task is to stop; only a refusal says anything.
    StopTask,
    /// The report of the context; `true` to print it too.
    Context(bool),
}

#[derive(Default)]
// What the protocol has told is kept by these, each on its own.
#[allow(clippy::struct_excessive_bools)]
pub struct Claude {
    sent: HashMap<String, Sent>,
    next: u64,
    /// Full access was asked for: what it still asks is allowed.
    full_access: bool,
    /// It says itself when a turn is over.
    tells_state: bool,
    /// The turn that runs was stopped.
    stopped: bool,
    /// How the turn ended, as its result said.
    outcome: Option<Outcome>,
    /// The place in the live blocks of each block of the message that is coming.
    blocks: HashMap<u64, usize>,
    /// The first message, when it is given at the start.
    prompt: Option<String>,
    /// The conversation, which is told on the command line.
    session: String,
    /// The mode that building goes on in once a plan is approved.
    build_mode: String,
    fast: bool,
    /// The CLI keeps the level of effort under Ultracode.
    pub keeps_level: bool,
    servers: mcp::Watch,
    /// When the turn that runs began, and whether the model answered in it: what tells that a goal is met.
    turn_since: u64,
    worked: bool,
    /// The skills that the MCP servers serve.
    pub skills: Skills,
    /// The attempt of the retry before, which a new run of retries does not come after.
    attempt: Option<u64>,
    /// A message of this turn said that the sign-in failed.
    unauthenticated: bool,
    /// What the user chose that the agent did not answer yet.
    chosen: Vec<String>,
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default()
}

impl Claude {
    pub fn new(session: String, full_access: bool, prompt: Option<String>) -> Self {
        let build_mode = if full_access { BYPASS } else { "default" };
        Self {
            full_access,
            prompt,
            session,
            build_mode: build_mode.to_owned(),
            ..Self::default()
        }
    }

    fn control(&mut self, core: &mut Core, sent: Sent, request: &Value) -> io::Result<()> {
        self.next += 1;
        let id = format!("orcxide-{}", self.next);
        self.sent.insert(id.clone(), sent);
        core.tell(&json!({"type": "control_request", "request_id": id, "request": request}))
    }

    fn reply(core: &mut Core, id: &Value, response: &Value) -> io::Result<()> {
        core.tell(&json!({
            "type": "control_response",
            "response": {"subtype": "success", "request_id": id, "response": response},
        }))
    }

    fn refuse(core: &mut Core, id: &Value, error: &str) -> io::Result<()> {
        core.tell(&json!({
            "type": "control_response",
            "response": {"subtype": "error", "request_id": id, "error": error},
        }))
    }

    /// Take over what Claude Code says of its goal.
    fn goal_reported(core: &mut Core, words: &str) {
        let Some(report) = goal::claude_report(words) else {
            return;
        };
        let goal = match report {
            goal::Report::Cleared => None,
            goal::Report::Set(objective) => Some(objective),
        };
        let goal = goal.map(|objective| {
            let held = core.live().goal.clone();
            held.filter(|held| held.status == "active" && held.objective == objective)
                .unwrap_or_else(|| Goal {
                    objective: objective.to_owned(),
                    status: "active".to_owned(),
                    at: goal::now(),
                    own: true,
                    ..Goal::default()
                })
        });
        core.goal(goal);
    }

    /// Count a check of the goal that did not find it met.
    fn goal_checked(core: &mut Core, message: &Value) {
        let Some(mut held) = core.live().goal.clone() else {
            return;
        };
        let content = &message["message"]["content"];
        let words = content
            .as_str()
            .or_else(|| content.pointer("/0/text").and_then(Value::as_str));
        let reason = words.and_then(|words| goal::claude_check(words, &held.objective));
        if let Some(reason) = reason {
            held.checks += 1;
            held.last_check = Some(reason.to_owned());
            // One that was taken as met is pursued again.
            "active".clone_into(&mut held.status);
            core.goal(Some(held));
        }
    }

    /// A turn that the model worked in and that ended well passed the check of the goal, which ran at its end:
    /// unless it was stopped, or something still runs in the background.
    fn goal_settled(&mut self, core: &mut Core, result: &Value) {
        let worked = std::mem::take(&mut self.worked);
        let Some(mut held) = core.live().goal.clone().filter(|g| g.status == "active") else {
            return;
        };
        if !worked {
            return;
        }
        let now = goal::now();
        held.seconds += now.saturating_sub(held.at.max(self.turn_since));
        held.at = now;
        let met = !self.stopped
            && text(result, "subtype") == "success"
            && result["is_error"] != true
            && core.live().tasks.is_empty();
        if met {
            "complete".clone_into(&mut held.status);
        }
        core.goal(Some(held));
    }

    fn read_servers(&mut self, core: &mut Core, print: bool) -> io::Result<()> {
        let request = json!({"subtype": "mcp_status"});
        self.control(core, Sent::Servers(print), &request)
    }

    fn order_server(&mut self, core: &mut Core, order: mcp::Order) -> io::Result<()> {
        let request = match &order {
            mcp::Order::Status => return self.read_servers(core, false),
            mcp::Order::Dismiss => {
                core.change(true, |live| {
                    live.mcp.sign_in = None;
                    live.mcp.failure = None;
                });
                return Ok(());
            }
            mcp::Order::SignIn { server } => {
                json!({"subtype": "mcp_authenticate", "serverName": server})
            }
            mcp::Order::Reconnect { server } => {
                json!({"subtype": "mcp_reconnect", "serverName": server})
            }
            mcp::Order::Toggle { server, enabled } => {
                json!({"subtype": "mcp_toggle", "serverName": server, "enabled": enabled})
            }
        };
        // One at a time.
        if core.live().mcp.pending.is_some() {
            return Ok(());
        }
        core.change(true, |live| {
            live.mcp.pending = Some(order.clone());
            live.mcp.failure = None;
        });
        self.control(core, Sent::Server(order), &request)
    }

    /// The answer to an order about a server; where it ended up is read after it.
    fn ordered(&mut self, core: &mut Core, order: &mcp::Order, response: &Value) -> io::Result<()> {
        let server = order.server().unwrap_or_default().to_owned();
        self.skills.forget(&server);
        let failed = (text(response, "subtype") == "error")
            .then(|| mcp::failure_words(text(response, "error")));
        let url = text(&response["response"], "authUrl");
        let sign_in =
            (matches!(order, mcp::Order::SignIn { .. }) && failed.is_none() && mcp::web_url(url))
                .then(|| mcp::SignIn {
                    server: server.clone(),
                    url: url.to_owned(),
                    callback: response["response"]["callbackExpected"] == true,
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

    fn read_context(&mut self, core: &mut Core, print: bool) -> io::Result<()> {
        let request = json!({"subtype": "get_context_usage"});
        self.control(core, Sent::Context(print), &request)
    }

    fn set_mode(&mut self, core: &mut Core, mode: &str) -> io::Result<()> {
        let request = json!({"subtype": "set_permission_mode", "mode": mode});
        self.control(core, Sent::Mode(mode.to_owned()), &request)
    }

    /// Whether the user chose `value`, which the agent has now taken: what a conversation is gone on with was set to
    /// is no choice.
    fn chose(&mut self, value: &str) -> bool {
        let at = self.chosen.iter().position(|chosen| chosen == value);
        at.map(|at| self.chosen.remove(at)).is_some()
    }

    fn set_model(&mut self, core: &mut Core, model: &str) -> io::Result<()> {
        let request = json!({"subtype": "set_model", "model": model});
        self.control(core, Sent::Model(model.to_owned()), &request)
    }

    fn set_flags(&mut self, core: &mut Core, sent: Sent, settings: &Value) -> io::Result<()> {
        let request = json!({"subtype": "apply_flag_settings", "settings": settings});
        self.control(core, sent, &request)
    }

    fn set_effort(&mut self, core: &mut Core, effort: &str) -> io::Result<()> {
        let sent = Sent::Effort(effort.to_owned());
        // Ultracode runs at the highest level but one unless a level is set beside it. It is left on unless it is
        // turned off, and where it keeps the level, a new one says that it stays.
        let flags = if effort == ULTRACODE {
            json!({"effortLevel": "xhigh", "ultracode": true})
        } else if self.keeps_level && core.saved.ultracode {
            json!({"effortLevel": effort, "ultracode": true})
        } else if core.saved.effort.as_deref() == Some(ULTRACODE) {
            json!({"effortLevel": effort, "ultracode": false})
        } else {
            json!({"effortLevel": effort})
        };
        self.set_flags(core, sent, &flags)
    }

    /// The mode that Claude Code says it is in.
    fn in_mode(&mut self, core: &mut Core, mode: &str) {
        if !MODES.contains(&mode) || core.saved.mode.as_deref() == Some(mode) {
            return;
        }
        if mode != "plan" {
            mode.clone_into(&mut self.build_mode);
        }
        core.set(|saved| saved.mode = Some(mode.to_owned()));
    }

    /// A request of Claude Code that it waits for.
    fn asked(&self, core: &mut Core, id: &Value, request: &Value) -> io::Result<()> {
        match text(request, "subtype") {
            "can_use_tool" => {}
            "elicitation" => {
                let server = text(request, "mcp_server_name");
                // One that can not be shown in full is told as declined.
                return match form::ask(server, request) {
                    Some(ask) => {
                        let id = json!({"request_id": id, "elicitation": true});
                        core.ask(Asked { id, ask })
                    }
                    None => Self::reply(core, id, &json!({"action": "decline"})),
                };
            }
            _ => return Self::refuse(core, id, "orcxide does not take this request"),
        }
        let tool = text(request, "tool_name").to_owned();
        let input = request.get("input").cloned().unwrap_or_else(|| json!({}));
        let tool_use = request.get("tool_use_id").cloned().unwrap_or(Value::Null);
        let needs_person = matches!(tool.as_str(), "AskUserQuestion" | "ExitPlanMode")
            || request.get("requires_user_interaction") == Some(&Value::Bool(true));
        if self.full_access && !needs_person {
            let allowed =
                json!({"behavior": "allow", "updatedInput": input, "toolUseID": tool_use});
            return Self::reply(core, id, &allowed);
        }
        let suggestions = request
            .get("permission_suggestions")
            .filter(|s| s.as_array().is_some_and(|s| !s.is_empty()));
        let ask = if tool == "AskUserQuestion" && !orcxide_core::questions_of(&input).is_empty() {
            Ask::Question { input }
        } else {
            Ask::Approval {
                tool: tool.clone(),
                input,
                always: suggestions.is_some() && tool != "ExitPlanMode",
            }
        };
        // What the answer is made of is kept with the request.
        let id = json!({
            "request_id": id,
            "tool_use_id": tool_use,
            "suggestions": suggestions.cloned().unwrap_or(Value::Null),
        });
        core.ask(Asked { id, ask })
    }

    fn event(&mut self, core: &mut Core, event: &Value) -> io::Result<()> {
        let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
        match text(event, "type") {
            "message_start" => {
                self.blocks.clear();
                core.woken();
                core.change(false, |live| live.blocks.clear());
            }
            "content_block_start" => {
                let block = event.get("content_block").unwrap_or(&Value::Null);
                let thought = match text(block, "type") {
                    "text" => false,
                    "thinking" => true,
                    _ => return Ok(()),
                };
                let mut at = 0;
                core.change(false, |live| {
                    at = live.blocks.len();
                    live.blocks.push(Block {
                        thought,
                        text: String::new(),
                    });
                });
                self.blocks.insert(index, at);
            }
            "content_block_delta" => {
                let delta = event.get("delta").unwrap_or(&Value::Null);
                let (field, shown) = match text(delta, "type") {
                    "text_delta" => ("text", true),
                    "thinking_delta" => ("thinking", false),
                    _ => return Ok(()),
                };
                let said = text(delta, field);
                if let Some(&at) = self.blocks.get(&index) {
                    core.change(false, |live| {
                        if let Some(block) = live.blocks.get_mut(at) {
                            block.text.push_str(said);
                        }
                    });
                }
                if shown {
                    core.reply.push_str(said);
                    core.show(said)?;
                }
            }
            // Written whole now: the window need not wait for the next piece.
            "content_block_stop" => core.change(true, |_| {}),
            _ => {}
        }
        Ok(())
    }

    fn system(&mut self, core: &mut Core, message: &Value) -> io::Result<()> {
        match text(message, "subtype") {
            "status" => {
                if text(message, "status") == "compacting" {
                    core.doing(Some(Activity::Compacting));
                } else {
                    core.doing(None);
                }
                self.in_mode(core, text(message, "permissionMode"));
            }
            "compact_boundary" => core.doing(None),
            // A warning of Claude Code, such as that a hook blocked what was said.
            "informational" => {
                if let Some(words) = orcxide_core::claude_warning(message) {
                    core.show(&format!("\n{words}\n"))?;
                    core.change(true, |live| live.notices.push(words));
                }
            }
            // A sub-agent is stopped by the name of its task.
            "task_started" if text(message, "task_type") == "local_agent" => {
                let call = text(message, "tool_use_id").to_owned();
                let task = text(message, "task_id").to_owned();
                if !call.is_empty() && !task.is_empty() {
                    core.change(true, |live| live.tasks.push((call, task)));
                }
            }
            "task_started" if text(message, "task_type") == "local_workflow" => {
                let name = [text(message, "workflow_name"), text(message, "description")]
                    .into_iter()
                    .find(|name| !name.is_empty())
                    .unwrap_or("Workflow")
                    .to_owned();
                let run = Workflow {
                    task: text(message, "task_id").to_owned(),
                    name,
                    ..Workflow::default()
                };
                core.change(true, |live| live.workflows.push(run));
            }
            "task_progress" => {
                let (task, progress) = (text(message, "task_id"), &message["workflow_progress"]);
                if progress.is_array() && core.live().workflows.iter().any(|run| run.task == task) {
                    core.change(true, |live| {
                        for run in live.workflows.iter_mut().filter(|run| run.task == task) {
                            run.take(progress);
                        }
                    });
                }
            }
            "task_notification" => {
                let failed = text(message, "status") == "failed";
                Self::task_over(core, text(message, "task_id"), failed);
            }
            "task_updated" => {
                let patch = message.get("patch").unwrap_or(&Value::Null);
                let status = text(patch, "status");
                if matches!(status, "completed" | "failed" | "killed") {
                    Self::task_over(core, text(message, "task_id"), status == "failed");
                }
            }
            "init" => {
                self.in_mode(core, text(message, "permissionMode"));
                let id = text(message, "session_id");
                if !id.is_empty() {
                    core.session(id)?;
                }
            }
            "session_state_changed" => {
                self.tells_state = true;
                match text(message, "state") {
                    "running" => core.woken(),
                    "idle" => self.turn_over(core),
                    _ => {}
                }
            }
            "api_retry" => {
                let words = retry_words(message);
                let attempt = message.get("attempt").and_then(Value::as_u64);
                let new_run = attempt
                    .zip(self.attempt)
                    .is_none_or(|(next, last)| next <= last);
                self.attempt = attempt;
                core.change(true, |live| live.retrying(words.clone(), new_run));
                core.doing(Some(Activity::Retrying(retry_of(message))));
                core.show(&format!("\n{words}\n"))?;
            }
            _ => {}
        }
        Ok(())
    }

    fn task_over(core: &mut Core, task: &str, failed: bool) {
        let runs = |run: &Workflow| run.task == task && run.failed.is_none();
        if core.live().workflows.iter().any(runs) {
            core.change(true, |live| {
                for run in live.workflows.iter_mut().filter(|run| runs(run)) {
                    run.over(failed);
                }
            });
        }
        if core.live().tasks.iter().any(|(_, id)| id == task) {
            core.change(true, |live| live.tasks.retain(|(_, id)| id != task));
        }
    }

    fn turn_over(&mut self, core: &mut Core) {
        if !core.working {
            return;
        }
        core.doing(None);
        let outcome = if std::mem::take(&mut self.stopped) {
            core.change(true, |live| live.interrupted = true);
            Some(Outcome::Cancellation)
        } else {
            self.outcome.take()
        };
        core.turn_over(outcome);
        // A report that can not be asked for leaves the last one.
        let _ = self.read_context(core, false);
    }

    fn result(&mut self, core: &mut Core, message: &Value) -> io::Result<()> {
        let failed = message.get("is_error") == Some(&Value::Bool(true));
        // A turn that was stopped ends as an error too, which says nothing new.
        if failed && !self.stopped {
            let said = text(message, "result");
            let errors = message.get("errors").and_then(Value::as_array);
            let listed: Vec<&str> = errors
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let words = match (said.is_empty(), listed.is_empty()) {
                (false, _) => said.to_owned(),
                (true, false) => listed.join("\n"),
                (true, true) => tr("The agent reported an error.").to_owned(),
            };
            let status = message.get("api_error_status").and_then(Value::as_u64);
            self.outcome = Some(Outcome::Failure {
                rate_limit: status == Some(429),
            });
            core.error(&words)?;
            if signed_out(message, self.unauthenticated) {
                core.signed_out();
            }
        }
        self.goal_settled(core, message);
        self.unauthenticated = false;
        core.show("\n")?;
        if !self.tells_state {
            self.turn_over(core);
        }
        Ok(())
    }

    fn responded(&mut self, core: &mut Core, response: &Value) -> io::Result<()> {
        let Some(sent) = self.sent.remove(text(response, "request_id")) else {
            return Ok(());
        };
        let sent = match sent {
            Sent::Server(order) => return self.ordered(core, &order, response),
            sent => sent,
        };
        // Older versions do not know the request; then there is no report.
        if let Sent::Context(print) = sent {
            if let Some(report) = Report::of_claude(&response["response"]) {
                core.change(true, |live| live.context = Some(report));
            }
            if print && text(response, "subtype") != "error" {
                core.note(context_of(&response["response"]))?;
            }
            return Ok(());
        }
        if sent == Sent::Initialize && text(response, "subtype") != "error" {
            core.ready = true;
            listed(
                core,
                response.get("response"),
                self.keeps_level,
                &mut self.skills,
            );
            let account = response["response"]["account"].clone();
            // Only an account of a plan is given the skills of servers.
            if account["subscriptionType"].is_string() {
                self.skills.signed_in_as(account);
                self.read_servers(core, false)?;
            }
        }
        if text(response, "subtype") == "error" {
            if sent == Sent::Settings {
                return Ok(());
            }
            let error = text(response, "error");
            return match sent {
                Sent::Initialize => core.over(error),
                // Claude Code skips its permissions only when it was started to; else it is done here.
                Sent::Mode(mode) if mode == BYPASS => {
                    self.full_access = true;
                    self.in_mode(core, BYPASS);
                    Ok(())
                }
                _ => core.error(error),
            };
        }
        match sent {
            Sent::Model(model) => {
                if self.chose(&model) {
                    core.pick(Some(&model), None);
                }
                core.run_model(&model);
            }
            Sent::Effort(effort) => {
                if self.chose(&effort) {
                    core.pick(None, Some(&effort));
                }
                if self.keeps_level && effort == ULTRACODE {
                    core.set(|saved| {
                        saved.effort = Some("xhigh".to_owned());
                        saved.ultracode = true;
                    });
                } else {
                    core.set(|saved| saved.effort = Some(effort));
                }
            }
            Sent::Ultracode(on) => core.set(|saved| saved.ultracode = on),
            Sent::Mode(mode) => {
                self.full_access = mode == BYPASS;
                self.in_mode(core, &mode);
            }
            Sent::Fast(fast) => self.fast = fast,
            Sent::Servers(print) => {
                let listed = response["response"]["mcpServers"].as_array();
                let servers: Vec<mcp::Server> = listed
                    .into_iter()
                    .flatten()
                    .map(mcp::claude_server)
                    .collect();
                if print {
                    core.show(&format!("\n{}\n", servers_note(&servers)))?;
                }
                core.change(true, |live| live.mcp.listed(servers));
                let rows = response["response"]["mcpServers"].as_array().cloned();
                if self.skills.servers(rows.unwrap_or_default()) {
                    self.control(core, Sent::Settings, &json!({"subtype": "get_settings"}))?;
                }
            }
            Sent::Settings => self.skills.look(response["response"].clone()),
            Sent::Initialize
            | Sent::Interrupt
            | Sent::Server(_)
            | Sent::Context(_)
            | Sent::StopTask => {}
        }
        Ok(())
    }

    fn user_message(core: &mut Core, words: &str, pictures: &[PathBuf]) -> io::Result<()> {
        Self::message(core, words, words, pictures, false)
    }

    /// Send `prompt`, which was composed of `words` and of what a server said: nothing in it is to be read as a
    /// path or a command.
    fn composed(
        core: &mut Core,
        words: &str,
        prompt: &str,
        pictures: &[PathBuf],
    ) -> io::Result<()> {
        Self::message(core, words, prompt, pictures, true)
    }

    fn message(
        core: &mut Core,
        typed: &str,
        words: &str,
        pictures: &[PathBuf],
        composed: bool,
    ) -> io::Result<()> {
        let mut content = Vec::new();
        let mut unread = Vec::new();
        for path in pictures {
            match Core::picture(path) {
                Some((mime, data)) => content.push(json!({
                    "type": "image",
                    "source": {"type": "base64", "media_type": mime, "data": data},
                })),
                // The agent can read it itself.
                None => unread.push(path.to_string_lossy().into_owned()),
            }
        }
        if !words.is_empty() {
            unread.push(words.to_owned());
        }
        if !unread.is_empty() {
            content.push(json!({"type": "text", "text": unread.join("\n")}));
        }
        core.turn_begins(typed)?;
        let mut message = json!({
            "type": "user",
            "message": {"role": "user", "content": content},
            "parent_tool_use_id": null,
            "session_id": "",
        });
        if composed {
            message["client_composed"] = true.into();
        }
        core.tell(&message)
    }
}

/// How full the context is, and with what.
fn context_of(response: &Value) -> String {
    let number = |value: &Value, name: &str| value.get(name).and_then(Value::as_u64).unwrap_or(0);
    let used = number(response, "totalTokens").to_string();
    let window = number(response, "maxTokens").to_string();
    let total = trf("Context: {} of {} tokens", &[&used, &window]);
    let categories = response["categories"].as_array();
    let parts: Vec<String> = categories
        .into_iter()
        .flatten()
        .map(|part| format!("- {}: {}", text(part, "name"), number(part, "tokens")))
        .collect();
    format!("{total}\n\n{}", parts.join("\n"))
}

/// Whether the failed turn of `result` asks for a sign-in, as Orca tells it apart from other refusals: Claude names
/// a refused request and a failing server `authentication_failed` too.
fn signed_out(result: &Value, unauthenticated: bool) -> bool {
    let words = text(result, "result").to_ascii_lowercase();
    if matches!(
        text(result, "api_error"),
        "token_revoked" | "api_key_auth_disabled"
    ) {
        return true;
    }
    let status = result.get("api_error_status").and_then(Value::as_u64);
    let upstream = [
        "<html",
        "<!doctype html",
        "bad gateway",
        "gateway timeout",
        "service unavailable",
        "overloaded_error",
    ];
    if status.is_some_and(|status| status != 401)
        || upstream.iter().any(|sign| words.contains(sign))
    {
        return false;
    }
    unauthenticated
        || status == Some(401)
        || words.contains("not logged in")
        || words.contains("please run /login")
}

/// The request that is retried, for the line that counts down to it.
fn retry_of(message: &Value) -> Retry {
    let number = |name| message.get(name).and_then(Value::as_u64);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let after = message.get("retry_delay_ms").and_then(Value::as_f64);
    let after = after.and_then(|after| Duration::try_from_secs_f64(after / 1000.0).ok());
    Retry {
        attempt: number("attempt"),
        most: number("max_retries"),
        at_ms: after.and_then(|after| u64::try_from((now + after).as_millis()).ok()),
        ..Retry::of(number("error_status"), text(message, "error"), false)
    }
}

/// What makes Claude give its thinking as a summary, as Orca asks of a CLI that takes it.
pub const THINKING_DISPLAY: [&str; 2] = ["--thinking-display", "summarized"];

/// Whether the CLI that says `version` takes [`THINKING_DISPLAY`]: one that does not would not start. Orca asks for it
/// from 2.1.94 on, and not where the version is not known.
pub fn takes_thinking_display(version: &str) -> bool {
    reaches(version, (2, 1, 94))
}

/// Whether the CLI that says `version` keeps the level of effort under Ultracode, which before 2.1.284 always ran at
/// the highest level but one. As in Orca, not where the version is not known.
pub fn keeps_level_under_ultracode(version: &str) -> bool {
    reaches(version, (2, 1, 284))
}

fn reaches(version: &str, first: (u64, u64, u64)) -> bool {
    let mut parts = version
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let found = (next(), next(), next());
    matches!(found, (Some(major), Some(minor), Some(patch)) if (major, minor, patch) >= first)
}

/// What a retried request says, in Orca's words.
fn retry_words(message: &Value) -> String {
    let number = |name| message.get(name).and_then(Value::as_u64);
    let mut words = vec![trf(
        "{} hit a temporary problem and is retrying.",
        &["Claude"],
    )];
    match (number("attempt"), number("max_retries")) {
        (Some(attempt), Some(most)) => words.push(trf(
            "Retry {} of {}.",
            &[&attempt.to_string(), &most.to_string()],
        )),
        (Some(attempt), None) => words.push(trf("Retry {}.", &[&attempt.to_string()])),
        (None, _) => {}
    }
    let error = text(message, "error");
    let status = number("error_status").map(|status| status.to_string());
    let last = [status.as_deref().unwrap_or_default(), error]
        .join(" ")
        .trim()
        .to_owned();
    if !last.is_empty() {
        words.push(trf("Last error: {}.", &[&last]));
    }
    words.join(" ")
}

/// The answers as Claude Code takes them: by the words of each question.
fn answers_of(input: &Value, answers: &[Answered]) -> Value {
    let questions = orcxide_core::questions_of(input);
    let mut given = serde_json::Map::new();
    for (question, answer) in questions.iter().zip(answers) {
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
        // A question that was left out stays out.
        if said.is_empty() {
            continue;
        }
        let value = if question.several {
            json!(said)
        } else {
            json!(said[0])
        };
        given.insert(question.text.clone(), value);
    }
    let mut input = input.clone();
    input["answers"] = Value::Object(given);
    input
}

impl Protocol for Claude {
    fn begin(&mut self, core: &mut Core) -> io::Result<()> {
        core.session(&self.session)?;
        self.control(core, Sent::Initialize, &json!({"subtype": "initialize"}))?;
        // What a conversation that is gone on with was set to.
        let saved = core.saved.clone();
        if let Some(model) = &saved.model {
            self.set_model(core, model)?;
        }
        if let Some(effort) = &saved.effort {
            self.set_effort(core, effort)?;
        } else if self.keeps_level && saved.ultracode {
            self.set_flags(core, Sent::Ultracode(true), &json!({"ultracode": true}))?;
        }
        if let Some(mode) = &saved.mode {
            self.set_mode(core, mode)?;
        } else if self.full_access {
            core.set(|saved| saved.mode = Some(BYPASS.to_owned()));
        }
        let words = tr("Ready. Type a message and press Enter; Escape stops a turn.");
        core.show(&format!("{words}\n"))?;
        match self.prompt.take() {
            Some(prompt) => {
                // What is typed here shows as it is typed; this was not.
                core.show(&format!("> {prompt}\n"))?;
                let told = core.told(&prompt);
                Self::user_message(core, &told, &[])
            }
            None => Ok(()),
        }
    }

    fn send(&mut self, core: &mut Core, words: String, pictures: Vec<PathBuf>) -> io::Result<()> {
        if !core.working {
            self.turn_since = goal::now();
        }
        // Claude Code itself keeps what comes during a turn, and folds it in where it can.
        match self.skills.called(&words) {
            None => Self::user_message(core, &words, &pictures),
            Some(Ok(prompt)) => Self::composed(core, &words, &prompt, &pictures),
            Some(Err(why)) => core.error(&why),
        }
    }

    fn command(&mut self, core: &mut Core, name: &str, rest: &str) -> io::Result<bool> {
        match (name, rest) {
            ("model", model) if !model.is_empty() => {
                self.chosen.push(model.to_owned());
                self.set_model(core, model)?;
            }
            ("effort", effort) if !effort.is_empty() => {
                self.chosen.push(effort.to_owned());
                self.set_effort(core, effort)?;
            }
            ("ultracode", on @ ("on" | "off")) if self.keeps_level => {
                let on = on == "on";
                self.set_flags(core, Sent::Ultracode(on), &json!({"ultracode": on}))?;
            }
            ("fast", "") => {
                let fast = !self.fast;
                self.set_flags(core, Sent::Fast(fast), &json!({"fastMode": fast}))?;
            }
            ("permissions", mode) if MODES.contains(&mode) => self.set_mode(core, mode)?,
            ("plan", prompt) => {
                self.set_mode(core, "plan")?;
                if !prompt.is_empty() {
                    let told = core.told(prompt);
                    Self::user_message(core, &told, &[])?;
                }
            }
            ("default", "") => {
                let mode = self.build_mode.clone();
                self.set_mode(core, &mode)?;
            }
            ("mcp", "") => self.read_servers(core, true)?,
            ("context", "") => self.read_context(core, true)?,
            // Its own commands and those of the project go to it.
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn stop(&mut self, core: &mut Core) -> io::Result<()> {
        self.stopped = true;
        core.forget_asked();
        // What was sent and not taken up is not for an agent that was stopped.
        let request = json!({"subtype": "interrupt", "cancel_queued": true});
        self.control(core, Sent::Interrupt, &request)
    }

    fn order(&mut self, core: &mut Core, order: Order) -> io::Result<()> {
        match order {
            Order::Mcp(order) => self.order_server(core, order),
            // Only its own `/goal` changes the goal of Claude Code, which has no pause.
            Order::Goal(Change::Clear) => Self::user_message(core, "/goal clear", &[]),
            Order::StopTask(task) => {
                let request = json!({"subtype": "stop_task", "task_id": task});
                self.control(core, Sent::StopTask, &request)
            }
            // These are taken before.
            Order::Goal(Change::Pause | Change::Resume)
            | Order::Turn(_)
            | Order::Dismiss
            | Order::Decline(_) => Ok(()),
        }
    }

    fn tick(&mut self, core: &mut Core) -> io::Result<()> {
        self.skills.take(core);
        if self.servers.due(&core.live().mcp, Instant::now()) {
            self.read_servers(core, false)?;
        }
        Ok(())
    }

    fn answer(&mut self, core: &mut Core, asked: Asked, reply: Reply) -> io::Result<()> {
        let id = asked.id["request_id"].clone();
        if asked.id["elicitation"] == true {
            return match form::answer(&asked.ask, &reply) {
                Ok((action, content)) => {
                    let mut response = json!({"action": action});
                    if !content.is_null() {
                        response["content"] = content;
                    }
                    Self::reply(core, &id, &response)
                }
                Err(why) => core.ask_again(asked, &why),
            };
        }
        let tool_use = asked.id["tool_use_id"].clone();
        let (tool, input) = match &asked.ask {
            Ask::Approval { tool, input, .. } => (tool.as_str(), input),
            Ask::Question { input } => ("AskUserQuestion", input),
        };
        let response = match reply {
            Reply::Allow => {
                json!({"behavior": "allow", "updatedInput": input, "toolUseID": tool_use})
            }
            Reply::Always => {
                // What it suggests is saved to settings files; "always" here is for this run.
                let suggested = asked.id["suggestions"].as_array().cloned();
                let kept: Vec<Value> = suggested
                    .unwrap_or_default()
                    .into_iter()
                    .map(|mut update| {
                        update["destination"] = "session".into();
                        update
                    })
                    .collect();
                json!({
                    "behavior": "allow",
                    "updatedInput": input,
                    "updatedPermissions": kept,
                    "toolUseID": tool_use,
                })
            }
            Reply::Answers(answers) => json!({
                "behavior": "allow",
                "updatedInput": answers_of(input, &answers),
                "toolUseID": tool_use,
            }),
            Reply::DenyWith(words) => {
                json!({"behavior": "deny", "message": words, "toolUseID": tool_use})
            }
            Reply::Deny => {
                let message = if tool == "ExitPlanMode" {
                    "The user asked you to keep planning. Revise the plan and call ExitPlanMode again."
                } else {
                    "User denied this action."
                };
                json!({"behavior": "deny", "message": message, "toolUseID": tool_use})
            }
        };
        Self::reply(core, &id, &response)?;
        // An approved plan is built in the mode that planning was entered from.
        if tool == "ExitPlanMode"
            && response["behavior"] == "allow"
            && core.saved.mode.as_deref() == Some("plan")
        {
            let mode = self.build_mode.clone();
            self.set_mode(core, &mode)?;
        }
        Ok(())
    }

    fn heard(&mut self, core: &mut Core, message: &Value) -> io::Result<()> {
        // What the sub-agents say is in their own transcripts.
        let of_child = message
            .get("parent_tool_use_id")
            .is_some_and(|parent| !parent.is_null());
        match text(message, "type") {
            "control_request" => {
                let id = message.get("request_id").cloned().unwrap_or_default();
                let request = message.get("request").unwrap_or(&Value::Null);
                self.asked(core, &id, request)
            }
            "control_cancel_request" => {
                let id = text(message, "request_id").to_owned();
                core.withdraw(|asked| text(asked, "request_id") == id)
            }
            "control_response" => {
                self.responded(core, message.get("response").unwrap_or(&Value::Null))
            }
            "stream_event" if !of_child => {
                core.doing(None);
                self.event(core, message.get("event").unwrap_or(&Value::Null))
            }
            "assistant" if !of_child => {
                self.unauthenticated |= text(message, "error") == "authentication_failed";
                let content = message
                    .pointer("/message/content")
                    .and_then(Value::as_array);
                let parts = content.into_iter().flatten();
                let words: String = parts
                    .filter_map(|part| part.get("text")?.as_str())
                    .collect();
                // What it says of itself, and not of the model.
                if message.pointer("/message/model") == Some(&json!("<synthetic>")) {
                    Self::goal_reported(core, &words);
                } else {
                    self.worked = true;
                }
                if !words.is_empty() {
                    core.last = words;
                }
                for part in content.into_iter().flatten() {
                    if text(part, "type") == "tool_use" {
                        core.show(&format!("\n• {}\n", text(part, "name")))?;
                    }
                }
                Ok(())
            }
            "user" if !of_child => {
                Self::goal_checked(core, message);
                Ok(())
            }
            "system" => self.system(core, message),
            "result" => self.result(core, message),
            _ => Ok(()),
        }
    }
}
