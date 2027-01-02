//! The commands that are run in a terminal, by a person or an agent.

pub mod accounts;
mod agent;
pub mod app;
mod artifacts;
pub mod automation;
pub mod bot;
mod browser;
pub mod bundled;
mod cleanup;
mod computer;
pub mod emulator;
mod files;
mod github;
pub mod google;
mod host;
mod inspect;
mod machine;
mod mcp;
mod orca;
mod orchestration;
mod plugin;
mod remote;
mod session_search;
mod skill;
mod speech;
mod teams;
mod terminal;
mod terminal_daemon;
mod tracker;
mod vm;

pub use automation::schedule;
pub use bot::chat_apps::run as chat_apps;
pub use bot::chat_apps::{
    Connected, connect as chat_apps_connect, connect_lark as chat_apps_connect_lark,
};
pub use orca::{Failure, cookie_answers, exit_code};
pub use orchestration::Asked;
pub use orchestration::handover;
#[cfg(test)]
pub use orchestration::preamble;
pub use orchestration::{
    Answered, Dock, DockRow, DockState, How, Lifetime, Mail, Moved, SessionWorker, Started,
    WorkerState, answer_approval, assignee_of, bot_workers, bots_started_workers, bound_plan,
    clear_failed, coordinator_of, dock, follow_restart, hold_approval, inbox, keep as keep_worker,
    lifetimes, linked_workers, live_worker_files, made_worktrees, mail_notice, noticed,
    reports_to_another, rewrite_mail, running_workers, settle, started, stop_plan, stop_worker,
    typed_message, typed_task, wake_idle, workers_of,
};

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use orcxide_core::{NewWorktree, Places, Projects, Removal, Roots, Status, find_command};
use orcxide_protocol::{ConnectError, runtime_directory};
use serde_json::json;

use crate::backend::{Backend, Change, Client, Repositories};
use crate::config::{BoardConfig, Config, history_places};

/// The words that are commands; anything else is a program to run in the window.
pub const COMMANDS: [&str; 48] = [
    "google",
    "gmail",
    "calendar",
    "contacts",
    "drive",
    "docs",
    "sheets",
    "agent-context",
    "jira",
    "linear",
    "tracker",
    "help",
    "repo",
    "worktree",
    "ports",
    "search",
    "terminal",
    "agent",
    "file",
    "chat",
    "account",
    "diagnostics",
    "skill",
    "skills",
    "mcp",
    "automation",
    "automations",
    "orchestration",
    "github",
    "app",
    "bot",
    "remote",
    "computer",
    "emulator",
    "speech",
    "browser",
    "plugin",
    "claude-teams",
    "workspace",
    "status",
    "open",
    "reference",
    "artifacts",
    "host",
    "window",
    "tab",
    "terminal-daemon",
    teams::SHIM_COMMAND,
];

pub const HELP: &str = "orcxide — work with agents in git worktrees

  orcxide [PROGRAM ARGS...]        open the window, with PROGRAM in its first terminal
  orcxide -- PROGRAM ARGS...       the same, for a PROGRAM that has the name of a command
  orcxide help                     this text

  orcxide repo list|show|add|set-base-ref|search-refs
                                   the repositories, as Orca has them; `orcxide help repo`
  orcxide repo add DIRECTORY       list a repository
  orcxide repo forget DIRECTORY    take it off the list; nothing on disk changes
  orcxide repo import [FILE]       add the repositories that Orca lists

  orcxide worktree list|show|current|create|set|rm
                                   the worktrees, as Orca has them; `orcxide help worktree`
  orcxide worktree create REPOSITORY NAME [--from REF]
  orcxide worktree remove DIRECTORY --force [--delete-branch]
                                   refused without --force, which says what would be lost
  orcxide worktree suspend|resume DIRECTORY
                                   run that script of orca.yaml
  orcxide vm recipe doctor ID      check a recipe of environmentRecipes in orca.yaml; `orcxide help vm`
  orcxide worktree set [--comment TEXT] [--name TEXT] [--status todo|in-progress|in-review|completed] [--force]
                                   a comment or name that there is already is replaced only with --force

  orcxide reference list|add|remove|find
                                   the issues and reviews of a workspace, as Orca has them; `orcxide help reference`
  orcxide workspace cleanup rules|rules set|preview|run|report
                                   the automatic cleanup rules, as Orca has them; `orcxide help workspace`
  orcxide status | open            whether a window and the daemon run; start a window when none does
  orcxide account select NAME|system --agent claude|codex|opencode|devin|muse [--force]
  orcxide agent models [--agent NAME]
  orcxide agent hooks status|on|off [--force]
  orcxide file open-changed        show every changed file of the worktree in the window
  orcxide diagnostics memory       what orcxide and each worktree take
  orcxide ports [--worktree SELECTOR] [--all]
                                   the listening ports of the workspace here, as `orca ports`
  orcxide search TEXT              conversations that say the words of TEXT: --scope, --limit, --cursor, --agent,
                                   --path, --since, --sort relevance|newest, --index-status, as `orca search`

  orcxide google status|client|connect|disconnect|default|bot
                                   the Google accounts of this computer, as Orca has them; `orcxide help google`
  orcxide gmail|calendar|contacts|drive|docs|sheets
                                   mail, events, people and files as a connected account; `orcxide help gmail`
  orcxide terminal list|show|read|send|wait|create|close
                                               as Orca has them; `orcxide help terminal`
  orcxide terminal create [--cwd DIR] [-- PROGRAM ARGS...]
  orcxide terminal read ID                     what its screen shows
  orcxide terminal send ID TEXT [--enter]
  orcxide terminal wait ID [--for TEXT] [--timeout SECONDS]
  orcxide terminal close ID --force           what runs in it is stopped

  orcxide agent launch --agent ID [--worktree SEL] [--prompt TEXT] [--model ID]
                                   start an agent in a workspace, as Orca has it; `orcxide help agent launch`
  orcxide artifacts share|update|unshare|list|delete
                                   share HTML or Markdown files by a link; `orcxide help artifacts`
  orcxide host name|list           this machine and the SSH hosts
  orcxide window list|focus        the windows that are open
  orcxide tab move --tab ID (--new-window | --window KEY | --back)
                                   move a tab between windows
  orcxide agent list|show|read|send|wait       the agents in terminals, by session ID, as Orca has them
  orcxide agent installed                      the agents and commands that can be started
  orcxide agent start NAME [--cwd DIR] [-- ARGS...]
  orcxide agent ps                             the agents started from here
  orcxide agent wait ID [--timeout SECONDS]    until it is done, waits for you or failed
  orcxide agent send|read TERMINAL ...         as `terminal send` and `terminal read`

  orcxide claude-teams [claude args...]
                                   Claude Code with Agent Teams in this terminal; teammates become panes beside it
  orcxide file changes             what changed here since the last commit
  orcxide file search TEXT         lines of the files here that hold TEXT
  orcxide file open|diff PATH      a file, or what changed in it, as a tab of its worktree
  orcxide chat list                past sessions of the agents, newest first
  orcxide chat read AGENT ID       what was said in one of Claude Code or Codex
  orcxide agent-context             every command and its flags, for agents to read
  orcxide skills installed|update  the skills that are there, and newer copies of those of orcxide
  orcxide account add              sign in to another account of Claude Code or Codex
  orcxide account list             the accounts of the configuration
  orcxide account rm               remove one, with what orcxide keeps of it
  orcxide account add claude|codex|opencode|devin|muse NAME DIRECTORY
  orcxide account remove claude|codex|opencode|devin|muse NAME
                                   only the configuration changes; signing in is the agent's own
  orcxide skills list|get TOPIC|install the skills that orcxide brings for the agents
  orcxide skill list               the skills of the agents, and of the repository here
  orcxide skill add DIRECTORY [--for claude|codex|shared]
  orcxide skill remove NAME [--for claude|codex|shared]
  orcxide skill install-cli [--for ...] [--force]
                                   teach the agents these commands; a skill changed by hand is replaced only
                                   when you agree, or with --force
  orcxide mcp list                 MCP servers of orcxide, of the agents and of the repository here
  orcxide mcp import NAME          print one of an agent as configuration of orcxide
  orcxide automations list|show|create|watch-pr|edit|trigger-options|remove|run|cancel-run|runs
                                   as Orca has them; `orcxide help automations`
  orcxide automation add NAME --schedule \"M H D M W\" --prompt TEXT
          [--agent claude|codex] [--cwd DIR] [--precheck COMMAND] [--grace MINUTES] [--reuse] [--disabled]
           [--workspace-mode existing|new_per_run] [--base-branch B] [--setup run|skip] [--model M]
           [--effort E] [--extra-agent-args ARGS] [--timezone ZONE] [--precheck-timeout SECONDS]
  orcxide automation add NAME --on github:issue|github:pr|github:checks-failed --prompt TEXT [--anyone]
  orcxide automation add NAME --on webhook --prompt TEXT   prints how to call it
  orcxide automation add NAME --once [--by TIME] [--on EVENT] --prompt TEXT    a wait of a bot, which wakes it once
  orcxide automation watch-pr OWNER/REPO#N [--by TIME|--for 2h] [--prompt TEXT]    wait for a pull request
  orcxide automation list|remove NAME|run NAME|runs NAME|pause NAME|resume NAME
  orcxide automation show NAME
  orcxide automation edit NAME [--name NEW] [--schedule CRON|--on EVENT] [--prompt TEXT] [--agent NAME]
          [--cwd DIR] [--precheck COMMAND] [--grace MINUTES] [--reuse|--fresh] [--enabled|--disabled] [--force]
          and the options of `add` from --workspace-mode to --precheck-timeout
                                   what is written over is lost only with --force
  orcxide automation cancel-run NAME --run ID [--force]
                                   a run that still counts as running is marked failed; its agent goes on
                                   the daemon runs them on time, while it lives
  orcxide orchestration run-create|task-create|task-list|dispatch|send|check|reply|ask ...
                                   coordinate agents, as Orca does; `orcxide help orchestration`
  orcxide github list              open pull requests and issues of the repository here, asked with `gh`
  orcxide github feedback NUMBER   failed checks and review comments of a pull request
  orcxide github approve NUMBER | merge NUMBER [--auto]
  orcxide linear issue|list|search|create|...   as Orca has them; `orcxide help linear`
  orcxide jira issue|list|search|create|...     as Orca has them; `orcxide help jira`
  orcxide computer click|scroll|drag|hotkey|... --app <app>, as Orca has them; `orcxide help computer`
  orcxide tracker list             open issues of Linear and Jira assigned to you; tokens from the environment
  orcxide tracker states linear|jira KEY
  orcxide tracker move|comment|title linear|jira KEY TEXT
  orcxide app install|uninstall    put orcxide in ~/.local/bin and the application menu, or take it away
  orcxide bot create NAME [--agent NAME] [--model ID] [--cwd DIR] [--template ID]
  orcxide bot templates
  orcxide bot set|chats|chats close|chats open|memory forget
                                   as Orca has them; `orcxide help bot set`
  orcxide bot list|show NAME|remove NAME
  orcxide bot start NAME [TASK]    an agent that reads the soul and memory of the bot
  orcxide bot connectors --offer github|google [--workspace OWNER/NAME]           show the owner a card that connects it
  orcxide bot google-setup show|start|step|need-user|set|answer|done|fail    from a chat of a bot, its setup of Google
  orcxide bot tools [--bot NAME]|add --source URL_OR_COMMAND [--name NAME]|rm --name NAME    MCP servers of one bot
  orcxide bot look-around set [--bot NAME] [--on|--off] [--every HOW-OFTEN] [--weekdays-only|--every-day] [--focus TEXT]
                                                           whether a bot looks for next steps; `bot suggest` is for a look
  orcxide bot create --offer --name NAME --purpose TEXT [--worktree NAME|ID]...
                                   from a chat of a bot, propose a new one on a card
  orcxide bot item add --title TEXT [--done-means TEXT] [--for bot:NAME] [--chat ID]    what a bot does for you
  orcxide bot item set ID --status needs-you --ask QUESTION --option CHOICE... [--expected-version N]
  orcxide bot item list [--here|--chat ID] [--link REF] [--limit N] [--cursor C]|show ID [--after eN]|comment ID --text TEXT [--file PATH]|done ID|cancel ID --reason TEXT|link ID REF
  orcxide bot item reassign ID --to bot:NAME|owner [--note TEXT]    over open work, done and cancel want --force
  orcxide bot share NAME --out FILE [--memory] [--note TEXT] [--force]    a copy to give away
  orcxide bot import FILE [--agent ID]     a bot from a copy; its automations are off
  orcxide bot import sources|read PATH|plan --file F|done --file F
                                   for a bot that takes one over from OpenClaw, Hermes or OpenBot
  orcxide bot group list|show ID|reply ID --body TEXT      the group chats of bots, --thread N
  orcxide bot github show|on|off|default|undefault NAME, watch|unwatch NAME OWNER/REPO, allow|deny NAME LOGIN, reply ID --body TEXT|--body-file F
                                   [--note path:line:text]... on lines of a pull request, up to 30
  orcxide remote list|worktrees HOST     repositories on SSH hosts, from the configuration
  orcxide remote mount|unmount HOST      work on their files here, with sshfs
  orcxide computer windows|screenshot FILE|type TEXT|key KEY|click X Y [left|middle|right]
                                   the desktop, on Wayland, once [computer] enabled = true
  orcxide browser goto|snapshot|click|fill|wait|tab ...   as Orca has them; `orcxide help browser`
  orcxide browser open URL|snapshot|click N|fill N TEXT|screenshot FILE|stop [--force]
                                   what was typed on a page, and the tabs, are lost only with --force
                                   a Chromium with its own profile; N is a number of the snapshot
  orcxide plugin install|update|uninstall ID, plugin catalog list|add|rm, plugin validate|inspect DIR
  orcxide plugin create DIR --template KIND, plugin release-entry DIR
  orcxide plugin list|show NAME|enable NAME|disable NAME
                                   commands, panels and themes of plugins, once enabled
  orcxide emulator devices|attach|tap|type|ax|screenshot|...
                                   Android devices and emulators; `orcxide help emulator`
  orcxide diagnostics              where things are, and what is found

  orcxide daemon [stop|restart]    the process that keeps terminals alive
  orcxide terminal-daemon status|restart --yes
                                   as Orca has them; `orcxide help terminal-daemon`

`list` (also of skills and bots), `ps`, `search`, `changes` and `diagnostics` take --json.
";

/// Why `words` are neither a command of orcxide nor a program to open the window with; nothing when they are one.
/// A program is one that can be run, found in `search` or, when it is named by a path, from `here`.
pub fn refusal(words: &[String], here: &Path, search: &OsStr) -> Option<String> {
    let first = words.first()?;
    let known = [
        "daemon",
        "hook",
        crate::acp::COMMAND,
        crate::structured::COMMAND,
        crate::screen_awake::COMMAND,
        crate::browser::owner::COMMAND,
        crate::browser::hold::COMMAND,
        "--",
        "--help",
        "-h",
    ];
    if known.contains(&first.as_str()) || COMMANDS.contains(&first.as_str()) {
        return None;
    }
    if first.starts_with('-') {
        return Some(format!("Unknown flag: {first}"));
    }
    let search = if first.contains('/') {
        here.as_os_str()
    } else {
        search
    };
    find_command(first, search)
        .is_none()
        .then(|| format!("Unknown command: {first}"))
}

/// The commands whose words are all for another program, and whose exit code is theirs.
pub fn passed_through(words: &[String]) -> Option<ExitCode> {
    let (first, rest) = words.split_first()?;
    match first.as_str() {
        "claude-teams" => Some(teams::launch(rest)),
        teams::SHIM_COMMAND => Some(teams::shim(rest)),
        _ => None,
    }
}

/// Run a command, and write what it answers to `out`.
pub fn run(words: &[String], here: &Path, out: &mut impl Write) -> Result<(), String> {
    if let Some(done) = orca::run(words, here, out) {
        return done;
    }
    // The words of a shared server are those of its program, `--json` among them.
    if let [first, second, rest @ ..] = words
        && first == "mcp"
    {
        match second.as_str() {
            "shared" => return crate::mcp_shared::shared(rest),
            "host" => return crate::mcp_shared::host(rest),
            _ => {}
        }
    }
    let (json, words): (Vec<&String>, Vec<&String>) =
        words.iter().partition(|word| *word == "--json");
    let words: Vec<String> = words.into_iter().cloned().collect();
    let json = !json.is_empty();
    match words.first().map(String::as_str) {
        Some("repo") => repo(&repositories()?, here, &words[1..], json, out),
        Some("worktree") => worktree(&repositories()?, here, &words[1..], json, out),
        Some("search") => session_search::run(&places_of_user()?, &words[1..], json, out),
        Some("terminal") => terminal::run(&Backend::daemon()?, here, &words[1..], json, out),
        Some("agent") => agent::run(&agent::Context::of_user()?, here, &words[1..], json, out),
        Some("file") => inspect::file(here, &words[1..], json, out),
        Some("chat") => inspect::chat(&words[1..], json, out),
        Some("automation") => automation::run(here, &words[1..], json, out),
        Some("orchestration") => Err(orchestration::unknown()),
        Some("github") => github::run(here, &words[1..], json, out),
        Some("tracker") => tracker::run(&words[1..], json, out),
        Some("app") => app::run(&words[1..], out),
        Some("bot") => bot::run(here, &words[1..], json, out),
        Some("plugin") => plugin::run(&words[1..], out),
        Some("browser") => browser::run(here, &words[1..], out),
        Some("computer") => computer::run(here, &words[1..], json, out),
        Some("remote") => remote::run(&words[1..], json, out),
        Some("mcp") => mcp::run(here, &words[1..], json, out),
        Some("skill") => skill::run(here, &words[1..], json, out),
        Some("account") => inspect::account(here, &words[1..]),
        Some("diagnostics") => inspect::diagnostics(&words[1..], json, out),
        _ => out
            .write_all(HELP.as_bytes())
            .map_err(|error| error.to_string()),
    }
}

/// Where the conversations are, of the user and of each account of the settings.
/// What the screen of terminal `id` of the daemon of `client` shows.
pub fn screen(client: &crate::backend::Client, id: u64) -> Option<String> {
    let rows = orca::older::terminal_screen(client, id).ok()?;
    Some(rows.join("\n"))
}

fn places_of_user() -> Result<Vec<Roots>, String> {
    let usual = Roots::of_user().ok_or("there is no home directory")?;
    let accounts = Config::load().map_or_default(|config| config.agents.accounts);
    // An account that shares the usual history would list it twice.
    let sharing = crate::account_sharing::Sharing::of_user();
    let apart: Vec<_> = accounts
        .into_iter()
        .filter(|a| !sharing.as_ref().is_some_and(|s| s.shares_history(a)))
        .collect();
    let places = history_places(Some(usual), &apart);
    Ok(places.into_iter().map(|(_, roots)| roots).collect())
}

fn usage() -> String {
    "unknown command: see `orcxide help`".to_owned()
}

/// A directory as given on the command line.
fn absolute(here: &Path, directory: &str) -> Result<PathBuf, String> {
    here.join(directory)
        .canonicalize()
        .map_err(|error| format!("{directory}: {error}"))
}

fn repo(
    repositories: &Repositories,
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        ["list"] => {
            let found: Vec<_> = repositories
                .list()
                .into_iter()
                .map(|p| p.repository)
                .collect();
            if as_json {
                return writeln!(out, "{}", json!(found)).map_err(|error| error.to_string());
            }
            found
                .iter()
                .try_for_each(|r| writeln!(out, "{}\t{}", r.name, r.path.display()))
                .map_err(|error| error.to_string())
        }
        ["import", ref files @ ..] if files.len() <= 1 => {
            let file = files
                .first()
                .map_or_else(orca_data, |file| Ok(here.join(file)))?;
            for directory in listed_by_orca(&file)? {
                let said = match repositories.change(Change::Add(directory.clone())) {
                    Ok(_) => "added".to_owned(),
                    Err(error) => error,
                };
                writeln!(out, "{}\t{said}", directory.display())
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        }
        ["add", directory] => {
            let change = Change::Add(absolute(here, directory)?);
            repositories.change(change).map(drop)
        }
        ["forget", directory] => {
            let change = Change::Forget(absolute(here, directory)?);
            repositories.change(change).map(drop)
        }
        _ => Err(usage()),
    }
}

/// Where Orca keeps what it lists, on Linux: the database of the profile in use, or the file that older versions wrote.
fn orca_data() -> Result<PathBuf, String> {
    let variable = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    variable("XDG_CONFIG_HOME")
        .or_else(|| variable("HOME").map(|home| home.join(".config")))
        .map(|config| orca_data_in(&config.join("orca")))
        .ok_or_else(|| "HOME is not set".to_owned())
}

fn orca_data_in(orca: &Path) -> PathBuf {
    let profile = std::fs::read_to_string(orca.join("orca-profile-index.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|index| index["activeProfileId"].as_str().map(str::to_owned));
    profile
        .map(|profile| orca.join("profiles").join(profile).join("profile-state.db"))
        .filter(|database| database.is_file())
        .unwrap_or_else(|| orca.join("orca-data.json"))
}

/// The list of repositories in a database of Orca, which is only read.
fn repositories_of_database(file: &Path) -> Result<serde_json::Value, String> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let database =
        rusqlite::Connection::open_with_flags(file, flags).map_err(|error| error.to_string())?;
    let payload: String = database
        .query_row(
            "SELECT payload FROM profile_state_documents WHERE domain = 'repos'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    serde_json::from_str(&payload).map_err(|error| error.to_string())
}

/// The directories of the repositories on this machine in what Orca keeps.
fn listed_by_orca(file: &Path) -> Result<Vec<PathBuf>, String> {
    let failed = |error: String| format!("{}: {error}", file.display());
    let repositories = if file.extension().is_some_and(|e| e == "db") {
        repositories_of_database(file).map_err(failed)?
    } else {
        let text = std::fs::read_to_string(file).map_err(|error| failed(error.to_string()))?;
        let data: serde_json::Value =
            serde_json::from_str(&text).map_err(|error| failed(error.to_string()))?;
        data["repos"].clone()
    };
    let repositories = repositories
        .as_array()
        .ok_or_else(|| failed("there is no list of repositories in it".to_owned()))?;
    Ok(repositories
        .iter()
        // Those on another host have paths of that host, and folders are not repositories.
        .filter(|r| r["connectionId"].is_null() && r["kind"] != "folder")
        .filter_map(|r| r["path"].as_str())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .collect())
}

/// The repositories as the window has them: of the daemon when one runs, which keeps them in memory, or else of the
/// files.
pub fn repositories() -> Result<Repositories, String> {
    let connected = runtime_directory().map(|directory| Client::connect(&directory));
    match connected {
        Some(Ok(client)) => Ok(Repositories::Daemon(std::sync::Arc::new(client))),
        Some(Err(ConnectError::Absent(_))) | None => {
            let places = Places::of_user().ok_or("there is no home directory")?;
            let projects = Projects::open(places).map_err(|error| error.to_string())?;
            Ok(Repositories::Local(Some(std::sync::Arc::new(projects))))
        }
        Some(Err(error)) => Err(error.to_string()),
    }
}

/// The statuses of the workspaces; a test reads those of no one.
pub fn board() -> BoardConfig {
    if cfg!(test) {
        return BoardConfig::default();
    }
    Config::load().map_or_default(|config| config.board)
}

fn status(word: &str) -> Option<Status> {
    // What the last of the usual ones was called here before.
    let word = if word == "done" { "completed" } else { word };
    let mut statuses = board().statuses.into_iter();
    statuses.find(|s| s.id.id() == word).map(|s| s.id)
}

/// `orcxide worktree ...`.
pub fn worktree(
    repositories: &Repositories,
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        ["list"] => {
            let projects = repositories.list();
            if as_json {
                return writeln!(out, "{}", json!(projects)).map_err(|error| error.to_string());
            }
            projects
                .iter()
                .flat_map(|p| p.worktrees.iter())
                .try_for_each(|w| {
                    let branch = w.branch.as_deref().unwrap_or("-");
                    writeln!(out, "{}\t{branch}", w.path.display())
                })
                .map_err(|error| error.to_string())
        }
        ["create", repository, name, ref options @ ..] => {
            let start = match options {
                [] => None,
                ["--from", start] => Some((*start).to_owned()),
                _ => return Err(usage()),
            };
            let mut wanted = NewWorktree {
                name: name.to_owned(),
                start,
                ..NewWorktree::default()
            };
            crate::config::Config::load()?.workspaces.place(&mut wanted);
            let repository = absolute(here, repository)?;
            let (made, notice) =
                repositories.change_noting(Change::Create { repository, wanted })?;
            if let Some(notice) = notice {
                eprintln!("orcxide: warning: {}", notice.sentence());
            }
            let details = orcxide_core::Details {
                from_cli: true,
                ..orcxide_core::Details::default()
            };
            repositories.change(Change::Details {
                path: made.clone(),
                details,
            })?;
            writeln!(out, "{}", made.display()).map_err(|error| error.to_string())
        }
        ["remove", directory, ref options @ ..] => {
            let mut how = Removal::default();
            for option in options {
                match *option {
                    "--force" => how.force = true,
                    "--delete-branch" => how.delete_branch = true,
                    _ => return Err(usage()),
                }
            }
            let path = absolute(here, directory)?;
            let repository = repositories
                .list()
                .into_iter()
                .find(|p| p.worktrees.iter().any(|w| w.path == path))
                .map(|p| p.repository.path)
                .ok_or("this is no worktree of a listed repository")?;
            let lost = orca::older::remove_worktree(here, how.force, &path)?;
            let change = Change::Remove {
                repository,
                path,
                how,
            };
            repositories.change(change)?;
            if !lost.is_empty() {
                writeln!(out, "lost: {}", lost.join(", ")).map_err(|error| error.to_string())?;
            }
            Ok(())
        }
        [step @ ("suspend" | "resume"), directory] => {
            let step = if step == "suspend" {
                orcxide_core::Step::Suspend
            } else {
                orcxide_core::Step::Resume
            };
            environment_step(repositories, &absolute(here, directory)?, step)
        }
        ["set", ref options @ ..] => set(repositories, here, options, out),
        _ => Err(usage()),
    }
}

/// Run the script of `orca.yaml` that suspends or resumes the environment of a worktree.
fn environment_step(
    repositories: &Repositories,
    path: &Path,
    step: orcxide_core::Step,
) -> Result<(), String> {
    let listed = repositories
        .list()
        .into_iter()
        .find(|p| p.worktrees.iter().any(|w| w.path == path))
        .ok_or("this is no worktree of a listed repository")?
        .repository;
    let (repository, settings) = (listed.path, listed.settings);
    let hooks = repositories.hooks(repository.clone(), path.to_owned())?;
    let name = step.name();
    let script = hooks
        .script(step)
        .ok_or_else(|| format!("orca.yaml has no {name} script"))?;
    if !hooks.trusted {
        return Err(format!(
            "the {name} script is not accepted; run it from the window once"
        ));
    }
    let secrets = orcxide_core::secret_environment(
        &orcxide_core::SecretTools::default(),
        &std::sync::Arc::default(),
        &repository,
        &settings.secrets,
    );
    orcxide_core::run_script(&repository, path, name, script, &settings.env, &secrets)
        .map_err(|error| error.to_string())
}

/// Write what is said about the workspace that holds `directory`. An empty text takes back what was said before.
fn set(
    repositories: &Repositories,
    here: &Path,
    options: &[&str],
    out: &mut impl Write,
) -> Result<(), String> {
    let (mut force, mut given, mut rest) = (false, Vec::new(), options);
    loop {
        match rest {
            [] => break,
            ["--force", more @ ..] => (force, rest) = (true, more),
            [option, value, more @ ..] => {
                given.push((*option, *value));
                rest = more;
            }
            _ => return Err(usage()),
        }
    }
    if given.is_empty() {
        return Err(usage());
    }
    let directory = here.canonicalize().map_err(|error| error.to_string())?;
    let (path, mut details) = repositories
        .list()
        .into_iter()
        .flat_map(|project| {
            let details = project.details;
            project.worktrees.into_iter().map(move |worktree| {
                let said = details.iter().find(|(path, _)| **path == worktree.path);
                let said = said.map_or_default(|(_, d)| d.clone());
                (worktree.path, said)
            })
        })
        .filter(|(path, _)| directory.starts_with(path))
        .max_by_key(|(path, _)| path.as_os_str().len())
        .ok_or("this directory is in no workspace of orcxide")?;
    let before = details.clone();
    for (option, value) in given {
        let text = (!value.trim().is_empty()).then(|| value.trim().to_owned());
        match option {
            "--comment" => details.comment = text,
            "--name" => details.name = text,
            "--status" => details.status = status(value).ok_or_else(usage)?,
            _ => return Err(usage()),
        }
    }
    let replaced = orca::older::set_details(here, force, &before, &details)?;
    repositories.change(Change::Details { path, details })?;
    if !replaced.is_empty() {
        writeln!(out, "replaced: {}", replaced.join(", ")).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::Arc;

    use super::*;

    #[test]
    fn what_is_not_understood_opens_no_window() {
        let search = std::env::var_os("PATH").unwrap_or_default();
        let said = |line: &str| {
            let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
            refusal(&words, Path::new("/"), &search)
        };
        let unknown = Some("Unknown command: automatons".to_owned());
        assert_eq!(said("automatons --help"), unknown);
        assert_eq!(said("automatons"), unknown);
        assert_eq!(said("--bogus sh"), Some("Unknown flag: --bogus".to_owned()));
        assert_eq!(said("-v"), Some("Unknown flag: -v".to_owned()));
        assert!(said("./no-such-program").is_some());
        for known in [
            "",
            "automation --help",
            "--help",
            "-h",
            "daemon stop",
            "hook done",
            "-- anything",
            "sh -c true",
            "/bin/sh",
            "bin/sh",
        ] {
            assert_eq!(said(known), None, "{known}");
        }
    }

    #[test]
    fn the_repositories_are_read_from_the_database_of_the_profile_of_orca() {
        let orca = std::env::temp_dir().join(format!("orcxide-orca-{}", std::process::id()));
        let profile = orca.join("profiles/local-default");
        std::fs::create_dir_all(&profile).expect("directory");
        std::fs::write(
            orca.join("orca-profile-index.json"),
            r#"{"activeProfileId":"local-default"}"#,
        )
        .expect("write");
        assert_eq!(orca_data_in(&orca), orca.join("orca-data.json"));
        let file = profile.join("profile-state.db");
        let database = rusqlite::Connection::open(&file).expect("database");
        database
            .execute_batch(
                "CREATE TABLE profile_state_documents (domain TEXT PRIMARY KEY, payload TEXT);
                 INSERT INTO profile_state_documents VALUES ('repos', '[
                     {\"path\":\"/w/demo\",\"kind\":\"git\"},
                     {\"path\":\"/w/notes\",\"kind\":\"folder\"},
                     {\"path\":\"/w/far\",\"connectionId\":\"ssh-1\"}]');",
            )
            .expect("rows");
        drop(database);
        assert_eq!(orca_data_in(&orca), file);
        assert_eq!(listed_by_orca(&file), Ok(vec![PathBuf::from("/w/demo")]));
        let _ = std::fs::remove_dir_all(&orca);
    }

    #[test]
    fn a_comment_is_written_on_the_workspace_one_is_in() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-{}", std::process::id()));
        let repository = root.join("repo");
        std::fs::create_dir_all(repository.join("inside")).expect("directory");
        let made = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repository)
            .env_remove("GIT_DIR")
            .status();
        assert!(made.is_ok_and(|status| status.success()));
        let places = Places {
            registry: root.join("registry.json"),
            worktrees: root.join("worktrees"),
        };
        let projects = Arc::new(Projects::open(places).expect("projects"));
        projects.add(&repository).expect("add");
        let repositories = Repositories::Local(Some(projects.clone()));
        let words = |words: &[&str]| words.iter().map(|&w| w.to_owned()).collect::<Vec<_>>();

        let inside = repository.join("inside");
        let set = words(&["set", "--comment", "tests pass", "--status", "in-review"]);
        let mut out = Vec::new();
        let mut run =
            |here: &Path, list: &[String]| worktree(&repositories, here, list, false, &mut out);
        run(&inside, &set).expect("set");
        run(&inside, &words(&["set", "--name", "login"])).expect("name");
        let details = projects.list().remove(0).details;
        let said = details.values().next().expect("details");
        assert_eq!(said.comment.as_deref(), Some("tests pass"));
        assert_eq!(
            (said.name.as_deref(), said.status),
            (Some("login"), Status::IN_REVIEW)
        );

        assert!(run(&root, &set).is_err());
        assert!(run(&inside, &words(&["set", "--status", "soon"])).is_err());
        assert!(run(&inside, &words(&["set", "--comment"])).is_err());
        run(&root, &words(&["create", "repo", "Next thing"])).expect_err("no commit yet");
        run(&inside, &words(&["list"])).expect("list");

        // What is there is written over or removed only with --force.
        let refused = run(&inside, &words(&["set", "--comment", "done"])).expect_err("kept");
        assert!(refused.contains("the comment \"tests pass\""), "{refused}");
        let refused = run(&inside, &words(&["set", "--name", ""])).expect_err("kept");
        assert!(refused.contains("the display name \"login\""), "{refused}");
        run(&inside, &set).expect("the same again");
        run(&inside, &words(&["set", "--comment", "done", "--force"])).expect("forced");
        let details = projects.list().remove(0).details;
        let said = details.values().next().expect("details");
        assert_eq!(said.comment.as_deref(), Some("done"));

        let git = |words: &[&str]| {
            let done = Command::new("git")
                .arg("-C")
                .arg(&repository)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(["-c", "commit.gpgsign=false"])
                .args(words)
                .status();
            assert!(done.is_ok_and(|status| status.success()), "{words:?}");
        };
        git(&["commit", "-q", "--allow-empty", "-m", "start"]);
        let other = root.join("other");
        let target = other.to_str().expect("text");
        git(&["worktree", "add", "-q", target]);
        std::fs::write(other.join("draft"), "unsaved").expect("write");
        let remove = words(&["remove", target]);
        let refused = run(&root, &remove).expect_err("kept");
        assert!(refused.contains("untracked: draft"), "{refused}");
        assert!(other.join("draft").is_file());
        run(&root, &words(&["remove", target, "--force"])).expect("removed");
        assert!(!other.exists());

        let out = String::from_utf8(out).expect("text");
        assert!(
            out.contains("repo") && out.contains("replaced: the comment"),
            "{out}"
        );
        assert!(out.contains("lost: untracked: draft"), "{out}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_repositories_of_orca_on_this_machine_are_taken() {
        let file = std::env::temp_dir().join(format!("orcxide-orca-{}.json", std::process::id()));
        std::fs::write(
            &file,
            r#"{"repos":[{"path":"/a"},{"path":"/b","connectionId":"host"},{"path":"/c","kind":"folder"},
                {"path":"relative"},{"path":"/d","kind":"git","connectionId":null}]}"#,
        )
        .expect("write");
        assert_eq!(
            listed_by_orca(&file),
            Ok(vec![
                std::path::PathBuf::from("/a"),
                std::path::PathBuf::from("/d")
            ])
        );
        std::fs::write(&file, "{}").expect("write");
        assert!(listed_by_orca(&file).is_err());
        let _ = std::fs::remove_file(&file);
    }
}
