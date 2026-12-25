//! A team: its panes under the names that tmux would give them, and what each command of tmux does to them.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c, under
//! `src/main/runtime/terminal/agent-teams/`: `claude-agent-teams-tmux-dispatcher.ts`,
//! `claude-agent-teams-pane-layout.ts`, `claude-agent-teams-pane-lifecycle.ts` and `claude-agent-teams-types.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use orcxide_protocol::SessionId;

use super::tmux;

/// The name of the pane of the one that leads.
pub const LEADER: &str = "%1";
const SESSION_NAME: &str = "orcxide";

/// Where a new pane goes, seen from the one it splits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Right,
    Below,
}

/// What a new pane runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// A shell command; a shell alone when empty.
    pub command: String,
    pub environment: Vec<(String, String)>,
    pub directory: PathBuf,
}

/// The terminals that the panes are.
pub trait Terminals {
    /// Start a pane beside `from`.
    fn split(&mut self, from: SessionId, side: Side, start: Start) -> Result<SessionId, String>;
    fn send(&mut self, session: SessionId, text: &str) -> Result<(), String>;
    /// The lines it retains.
    fn read(&mut self, session: SessionId) -> Result<Vec<String>, String>;
    fn focus(&mut self, session: SessionId) -> Result<(), String>;
    fn close(&mut self, session: SessionId) -> Result<(), String>;
    fn is_running(&mut self, session: SessionId) -> bool;
}

#[derive(Debug, Clone)]
struct Pane {
    name: String,
    session: SessionId,
    /// The split it came from, so that it can be started again in the same place.
    from: Option<(String, Side)>,
}

/// The layout that `select-layout main-vertical` asks for: the leader at the left, the others in a column.
#[derive(Debug, Clone, Default)]
struct Column {
    last: Option<String>,
}

pub struct Team {
    /// In the order they were made.
    panes: Vec<Pane>,
    next: usize,
    column: Option<Column>,
    focused_before: Option<String>,
    default_shell: String,
    /// What every pane of the team gets.
    environment: Vec<(String, String)>,
}

impl Team {
    pub fn new(
        leader: SessionId,
        default_shell: String,
        environment: Vec<(String, String)>,
    ) -> Self {
        Self {
            panes: vec![Pane {
                name: LEADER.to_owned(),
                session: leader,
                from: None,
            }],
            next: 2,
            column: None,
            focused_before: None,
            default_shell,
            environment,
        }
    }

    fn index(&self, name: &str) -> Result<usize, String> {
        self.panes
            .iter()
            .position(|pane| pane.name == name)
            .ok_or_else(|| format!("unknown pane: {name}"))
    }

    fn context(&self, index: usize) -> Vec<(&'static str, String)> {
        let pane = &self.panes[index];
        let mut context = vec![
            ("session_name", SESSION_NAME.to_owned()),
            ("session_id", "$0".to_owned()),
            ("client_control_mode", "0".to_owned()),
            ("window_id", "@0".to_owned()),
            ("window_index", "0".to_owned()),
            ("window_name", "agent-teams".to_owned()),
            ("window_active", "1".to_owned()),
            ("window_flags", "*".to_owned()),
            ("pane_id", pane.name.clone()),
            ("pane_index", index.to_string()),
            (
                "pane_active",
                if pane.name == LEADER { "1" } else { "0" }.to_owned(),
            ),
        ];
        let empty = [
            "pane_title",
            "pane_width",
            "pane_height",
            "pane_left",
            "pane_top",
            "window_width",
            "window_height",
        ];
        context.extend(empty.map(|name| (name, String::new())));
        context
    }

    /// The pane that a target of tmux names; none when it names the window.
    fn target(&self, target: &str) -> Result<Option<usize>, String> {
        if target.contains(':') || target == SESSION_NAME || target.starts_with('@') {
            return Ok(None);
        }
        self.index(target).map(Some)
    }

    /// The pane of `-t`, or the one the call comes from.
    fn pane(&self, args: &tmux::Args, from: &str) -> Result<usize, String> {
        self.index(args.value('t').unwrap_or(from))
    }

    /// Do one command of tmux, asked from the pane `from` in `directory`; gives what tmux would print.
    pub fn dispatch(
        &mut self,
        words: &[String],
        from: &str,
        directory: &Path,
        terminals: &mut impl Terminals,
    ) -> Result<String, String> {
        let (command, rest) = tmux::split_command(words)?;
        self.index(from)?;
        match command.as_str() {
            "-V" | "-v" => Ok("tmux 3.4\n".to_owned()),
            "show-options" | "show-option" | "show" => self.show_options(rest),
            "list-clients" | "lsc" => {
                let args = tmux::parse(rest, "Ft", "");
                let fallback = format!("{SESSION_NAME}:");
                let context = self.context(0);
                Ok(tmux::render(args.value('F'), &context, &fallback) + "\n")
            }
            "display-message" | "display" | "displayp" => self.display(rest, from),
            "split-window" | "splitw" => self.split_window(rest, from, directory, terminals),
            "respawn-pane" | "respawnp" => self.respawn(rest, from, directory, terminals),
            "select-layout" => self.select_layout(rest, from),
            "list-panes" | "lsp" => self.list_panes(rest, from),
            "send-keys" | "send" => {
                let args = tmux::parse(rest, "t", "l");
                let session = self.panes[self.pane(&args, from)?].session;
                let text = tmux::keys_text(&args.positional, args.flags.contains(&'l'));
                if !text.is_empty() {
                    terminals.send(session, &text)?;
                }
                Ok(String::new())
            }
            "capture-pane" | "capturep" => {
                let args = tmux::parse(rest, "ESt", "JNp");
                let session = self.panes[self.pane(&args, from)?].session;
                let lines = terminals.read(session)?;
                let tail = &lines[lines.len().saturating_sub(1000)..];
                Ok(if args.flags.contains(&'p') {
                    tail.join("\n") + "\n"
                } else {
                    String::new()
                })
            }
            "select-pane" | "selectp" => {
                let args = tmux::parse(rest, "PTt", "");
                // A style or a title only.
                if args.value('P').is_none() && args.value('T').is_none() {
                    let session = self.panes[self.pane(&args, from)?].session;
                    self.focused_before = Some(from.to_owned());
                    terminals.focus(session)?;
                }
                Ok(String::new())
            }
            "kill-pane" | "killp" => self.kill(rest, from, terminals),
            "last-pane" => {
                let before = self.focused_before.as_deref();
                if let Some(at) = before.and_then(|name| self.index(name).ok()) {
                    terminals.focus(self.panes[at].session)?;
                }
                Ok(String::new())
            }
            "resize-pane" | "resizep" | "set-option" | "set" | "set-window-option" | "setw"
            | "set-hook" | "refresh-client" | "attach-session" | "detach-client"
            | "source-file" | "wait-for" | "has-session" | "has" => Ok(String::new()),
            _ => Err(format!("unsupported command: {command}")),
        }
    }

    fn show_options(&self, rest: &[String]) -> Result<String, String> {
        let args = tmux::parse(rest, "t", "AagHopqsvw");
        let name = args.positional.last().map_or("", String::as_str);
        let value = match name {
            "extended-keys" => "on",
            "default-shell" => &self.default_shell,
            "focus-events" => "off",
            _ if args.flags.contains(&'q') => return Ok(String::new()),
            _ => return Err(format!("unsupported option: {name}")),
        };
        Ok(if args.flags.contains(&'v') {
            format!("{value}\n")
        } else {
            format!("{name} {value}\n")
        })
    }

    fn display(&self, rest: &[String], from: &str) -> Result<String, String> {
        let args = tmux::parse(rest, "Ft", "p");
        let at = match self.target(args.value('t').unwrap_or(from))? {
            Some(at) => at,
            None => self.index(from)?,
        };
        let format = if args.positional.is_empty() {
            args.value('F').map(str::to_owned)
        } else {
            Some(args.positional.join(" "))
        };
        Ok(tmux::render(format.as_deref(), &self.context(at), "") + "\n")
    }

    fn list_panes(&self, rest: &[String], from: &str) -> Result<String, String> {
        let args = tmux::parse(rest, "Ft", "");
        self.target(args.value('t').unwrap_or(from))?;
        let lines: Vec<String> = (0..self.panes.len())
            .map(|at| {
                let name = &self.panes[at].name;
                tmux::render(args.value('F'), &self.context(at), name)
            })
            .collect();
        Ok(lines.join("\n") + "\n")
    }

    fn select_layout(&mut self, rest: &[String], from: &str) -> Result<String, String> {
        let args = tmux::parse(rest, "t", "");
        let layout = args.positional.first().map_or("", String::as_str);
        if layout == "main-vertical" {
            let target = self.target(args.value('t').unwrap_or(from))?;
            let beside = target
                .map(|at| self.panes[at].name.clone())
                .filter(|name| name != LEADER);
            let last = self.column.take().and_then(|column| column.last);
            self.column = Some(Column {
                last: last.or(beside),
            });
        } else if !layout.is_empty() {
            self.column = None;
        }
        Ok(String::new())
    }

    fn environment_of(&self, name: &str, more: Vec<(String, String)>) -> Vec<(String, String)> {
        let mut environment = self.environment.clone();
        environment.extend(more);
        environment.push(("TMUX_PANE".to_owned(), name.to_owned()));
        environment
    }

    /// The newest pane of a teammate that is not among `skipped`.
    fn newest_teammate(&self, skipped: &BTreeSet<String>) -> Option<String> {
        self.panes
            .iter()
            .rev()
            .find(|pane| pane.name != LEADER && !skipped.contains(&pane.name))
            .map(|pane| pane.name.clone())
    }

    fn remove(&mut self, name: &str) {
        self.panes.retain(|pane| pane.name != name);
        if self.focused_before.as_deref() == Some(name) {
            self.focused_before = None;
        }
        if self.column.as_ref().and_then(|c| c.last.as_deref()) == Some(name) {
            let last = self.newest_teammate(&BTreeSet::new());
            if let Some(column) = &mut self.column {
                column.last = last;
            }
        }
    }

    /// The pane to split, which has to be one that runs: those that ended are forgotten.
    fn live_source(
        &mut self,
        wanted: (String, Side),
        fallback: Side,
        terminals: &mut impl Terminals,
    ) -> (String, Side, SessionId) {
        let (mut name, mut side) = wanted;
        loop {
            let at = self.index(&name).unwrap_or(0);
            let session = self.panes[at].session;
            // The one that leads is who asks, so it runs.
            if at == 0 || terminals.is_running(session) {
                return (self.panes[at].name.clone(), side, session);
            }
            self.remove(&name);
            (name, side) = self.newest_teammate(&BTreeSet::new()).map_or_else(
                || (LEADER.to_owned(), fallback),
                |teammate| (teammate, Side::Below),
            );
        }
    }

    fn split_window(
        &mut self,
        rest: &[String],
        from: &str,
        directory: &Path,
        terminals: &mut impl Terminals,
    ) -> Result<String, String> {
        let args = tmux::parse(rest, "ceFlpt", "PbdfhIvZ");
        let target = self.pane(&args, from)?;
        let beside = args.flags.contains(&'h');
        let column_end = self.column.as_ref().and_then(|c| c.last.clone());
        // `-h` of tmux places the new pane to the right.
        let wanted = match column_end {
            Some(last) if beside => (last, Side::Below),
            _ => (
                self.panes[target].name.clone(),
                if beside { Side::Right } else { Side::Below },
            ),
        };
        let fallback = if beside || self.column.is_some() {
            Side::Right
        } else {
            Side::Below
        };
        let name = format!("%{}", self.next);
        self.next += 1;
        let (source, side, session) = self.live_source(wanted, fallback, terminals);
        let start = Start {
            command: tmux::pane_command(&args.positional),
            environment: self.environment_of(&name, tmux::env_overrides(args.all('e'))),
            directory: args
                .value('c')
                .map_or_else(|| directory.to_owned(), PathBuf::from),
        };
        let session = terminals.split(session, side, start)?;
        self.panes.push(Pane {
            name: name.clone(),
            session,
            from: Some((source.clone(), side)),
        });
        if let Some(column) = &mut self.column {
            column.last = Some(name.clone());
        } else if side == Side::Right && source == LEADER {
            self.column = Some(Column {
                last: Some(name.clone()),
            });
        }
        if !args.flags.contains(&'P') {
            return Ok(String::new());
        }
        let context = self.context(self.panes.len() - 1);
        Ok(tmux::render(args.value('F'), &context, &name) + "\n")
    }

    /// A terminal cannot change its program, so the pane is closed and split again under the same name.
    fn respawn(
        &mut self,
        rest: &[String],
        from: &str,
        directory: &Path,
        terminals: &mut impl Terminals,
    ) -> Result<String, String> {
        let args = tmux::parse(rest, "cet", "k");
        let at = self.pane(&args, from)?;
        let name = self.panes[at].name.clone();
        if name == LEADER {
            return Err("refusing to respawn leader pane".to_owned());
        }
        let command = tmux::pane_command(&args.positional);
        if command.is_empty() {
            return Ok(String::new());
        }
        let others = BTreeSet::from([name.clone()]);
        let came = self.panes[at].from.clone();
        let origin = came
            .as_ref()
            .map(|(source, _)| source.clone())
            .filter(|source| *source != name && self.index(source).is_ok())
            .or_else(|| self.newest_teammate(&others))
            .unwrap_or_else(|| LEADER.to_owned());
        let fallback = match &came {
            Some((source, side)) if source == LEADER => *side,
            _ => Side::Right,
        };
        let side = if origin == LEADER {
            fallback
        } else {
            came.map_or(Side::Below, |(_, side)| side)
        };
        if terminals.is_running(self.panes[at].session) {
            terminals.close(self.panes[at].session)?;
        }
        let (source, side, session) = self.live_source((origin, side), fallback, terminals);
        let start = Start {
            command,
            environment: self.environment_of(&name, tmux::env_overrides(args.all('e'))),
            directory: args
                .value('c')
                .map_or_else(|| directory.to_owned(), PathBuf::from),
        };
        let started = terminals.split(session, side, start);
        match started {
            Ok(session) => {
                let at = self.index(&name)?;
                self.panes[at].session = session;
                self.panes[at].from = Some((source, side));
                Ok(String::new())
            }
            Err(error) => {
                self.remove(&name);
                Err(error)
            }
        }
    }

    fn kill(
        &mut self,
        rest: &[String],
        from: &str,
        terminals: &mut impl Terminals,
    ) -> Result<String, String> {
        let args = tmux::parse(rest, "t", "a");
        if args.flags.contains(&'a') {
            return Err("unsupported flag: -a".to_owned());
        }
        let at = self.pane(&args, from)?;
        let name = self.panes[at].name.clone();
        if name == LEADER {
            return Err("refusing to kill leader pane".to_owned());
        }
        if terminals.is_running(self.panes[at].session) {
            terminals.close(self.panes[at].session)?;
        }
        self.remove(&name);
        Ok(String::new())
    }
}
