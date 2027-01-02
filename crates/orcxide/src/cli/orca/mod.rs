//! The commands that have the names, flags, output and help of Orca's.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/arguments/args.ts`,
//! `src/cli/arguments/flags.ts`, `src/cli/discovery/help.ts`, `src/cli/discovery/flag-help-text.ts`,
//! `src/cli/output/command-result-output.ts`, `src/cli/output/cli-error.ts` and, for the specifications in the modules
//! below this one, `src/cli/specs/`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use orcxide_core::SecretTools;
use serde_json::{Value, json};

use crate::github::trackers::Tracker;
use crate::i18n::trf;
use crate::integrations::Stored;

mod browser;
pub use browser::cookie_import::said as cookie_answers;
pub use browser::own_tab;
mod context;
mod hosts;
mod jira;
mod linear;
mod links;
mod members;
pub mod older;
mod ports;
mod reference;

pub use worktree::path_of_user as worktree_path;
mod repo;
pub use repo::project_path;
pub(super) mod terminal;
mod visual;
pub mod window_target;
mod worktree;

pub use browser::{places_of, workspace_key};

pub use worktree::offered as offered_worktree;

/// One command: what Orca calls it, what it takes, and what does it.
pub struct Spec {
    /// The words, as `worktree rm`.
    pub path: &'static str,
    /// Other words for it.
    pub aliases: &'static [&'static str],
    pub summary: &'static str,
    /// Without the leading `orcxide `.
    pub usage: &'static str,
    /// The flags besides `--help` and `--json`, separated by spaces.
    pub flags: &'static str,
    /// Those of them that take no value.
    pub switches: &'static str,
    /// The names of the words that may stand in place of flags. A name that ends in `...` takes every word left.
    pub positional: &'static [&'static str],
    pub notes: &'static [&'static str],
    pub examples: &'static [&'static str],
    pub run: fn(&Call) -> Result<Reply, Failure>,
}

/// Between the values of a flag that was given more than once.
const REPEATED: char = '\0';

/// What every specification starts from.
pub const SPEC: Spec = Spec {
    path: "",
    aliases: &[],
    summary: "",
    usage: "",
    flags: "",
    switches: "",
    positional: &[],
    notes: &[],
    examples: &[],
    run: |_| Err(Failure::new("runtime_error", "not a command")),
};

const GROUPS: &[&[Spec]] = &[
    context::SPECS,
    crate::cli::accounts::SPECS,
    browser::SPECS,
    browser::advanced::SPECS,
    browser::capture::SPECS,
    browser::environment::SPECS,
    browser::cookie_import::SPECS,
    browser::profile::SPECS,
    browser::extension::SPECS,
    crate::cli::agent::SPECS,
    crate::cli::agent::conversations::SPECS,
    crate::cli::artifacts::SPECS,
    crate::cli::automation::orca::SPECS,
    crate::cli::bot::orca::SPECS,
    crate::cli::bot::reply::SPECS,
    crate::cli::machine::SPECS,
    crate::cli::plugin::SPECS,
    crate::cli::cleanup::SPECS,
    crate::cli::emulator::SPECS,
    crate::cli::files::SPECS,
    crate::cli::google::SPECS,
    crate::cli::google::GMAIL_SPECS,
    crate::cli::google::CALENDAR_SPECS,
    crate::cli::google::FILE_SPECS,
    crate::cli::host::SPECS,
    crate::cli::computer::specs::SPECS,
    crate::cli::computer::specs::ELEMENT_SPECS,
    crate::cli::speech::SPECS,
    crate::cli::bundled::SPECS,
    jira::SPECS,
    ports::SPECS,
    linear::SPECS,
    reference::SPECS,
    crate::cli::orchestration::SPECS,
    repo::SPECS,
    terminal::SPECS,
    crate::cli::terminal_daemon::SPECS,
    crate::cli::vm::SPECS,
    worktree::SPECS,
];

/// A command as it was given.
pub struct Call<'a> {
    /// Where it was given.
    pub here: &'a Path,
    flags: BTreeMap<String, Option<String>>,
}

impl Call<'_> {
    pub fn has(&self, flag: &str) -> bool {
        self.flags.contains_key(flag)
    }

    /// The value of a flag, when it was given one that is not empty.
    pub fn optional(&self, flag: &str) -> Option<&str> {
        self.allowing_empty(flag).filter(|value| !value.is_empty())
    }

    pub fn allowing_empty(&self, flag: &str) -> Option<&str> {
        self.flags.get(flag)?.as_deref()
    }

    pub fn required(&self, flag: &str) -> Result<&str, Failure> {
        self.optional(flag)
            .ok_or_else(|| Failure::argument(format!("Missing required --{flag}")))
    }

    /// Every value of a flag that may be repeated.
    pub fn all(&self, flag: &str) -> Vec<&str> {
        self.optional(flag)
            .map_or_default(|values| values.split(REPEATED).collect())
    }

    pub fn positive(&self, flag: &str) -> Result<Option<u64>, Failure> {
        let Some(value) = self.allowing_empty(flag) else {
            return Ok(None);
        };
        match value.parse() {
            Ok(number) if number > 0 => Ok(Some(number)),
            _ => Err(Failure::argument(format!(
                "Invalid positive integer for --{flag}"
            ))),
        }
    }
}

/// The code that a command which did what it was asked ends with, when it is not 0.
static EXIT: AtomicU8 = AtomicU8::new(0);

pub fn set_exit_code(code: u8) {
    EXIT.store(code, Ordering::Relaxed);
}

pub fn exit_code() -> u8 {
    EXIT.load(Ordering::Relaxed)
}

/// What a command answers: the result that `--json` gives, and the text for a person.
pub struct Reply {
    pub result: Value,
    pub text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
    pub next: Vec<String>,
    /// The repositories of a project that a wrong `--member` could have meant.
    pub known_members: Vec<Value>,
}

impl Failure {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            next: Vec::new(),
            known_members: Vec::new(),
        }
    }

    /// As a person is told it.
    fn told(self) -> String {
        self.next.iter().fold(self.message, |mut said, step| {
            let _ = write!(said, "\nNext step: {step}");
            said
        })
    }

    pub fn argument(message: impl Into<String>) -> Self {
        Self::new("invalid_argument", message)
    }

    pub fn runtime(error: impl Into<Box<dyn std::error::Error>>) -> Self {
        Self::new("runtime_error", error.into().to_string())
    }

    pub fn next(mut self, step: impl Into<String>) -> Self {
        self.next.push(step.into());
        self
    }
}

/// Refuse what deletes or writes over something unless `--force` is given, saying what would be lost. Orca does not
/// ask everywhere; orcxide does.
pub fn confirmed(call: &Call, lost: &str) -> Result<(), Failure> {
    if call.has("force") {
        return Ok(());
    }
    Err(Failure::new(
        "confirmation_required",
        format!("Nothing was done. This would be lost: {lost}"),
    )
    .next("Pass --force to do it anyway."))
}

/// A call as the command line makes it, for a test of a command.
#[cfg(test)]
pub fn test_call<'a>(command: &str, here: &'a Path, words: &[&str]) -> Call<'a> {
    let spec = specs()
        .find(|spec| spec.path == command)
        .expect("a command");
    call(spec, here, words).expect("flags")
}

/// The text of `--body`, or of the file that `--body-file` names; `-` is the standard input.
fn body(call: &Call) -> Result<Option<String>, Failure> {
    text_or_file(call, "body")
}

/// The text of `--NAME`, or of the file that `--NAME-file` names; `-` is the standard input.
pub fn text_or_file(call: &Call, name: &str) -> Result<Option<String>, Failure> {
    let flag_file = format!("{name}-file");
    let file = match (call.optional(name), call.optional(&flag_file)) {
        (Some(_), Some(_)) => {
            return Err(Failure::argument(format!(
                "Pass --{name} or --{flag_file}, not both."
            )));
        }
        (Some(text), None) => return Ok(Some(text.to_owned())),
        (None, None) => return Ok(None),
        (None, Some(file)) => file,
    };
    let read = if file == "-" {
        std::io::read_to_string(std::io::stdin())
    } else {
        std::fs::read_to_string(call.here.join(file))
    };
    read.map(Some)
        .map_err(|error| Failure::argument(format!("{file}: {error}")))
}

/// What a tracker says, without what would steer the terminal it is shown in.
fn safe(text: &str) -> String {
    text.chars()
        .filter(|&c| !c.is_control() || c == '\n')
        .collect()
}

/// The environment, and for the trackers what the window keeps.
pub fn environment(name: &str) -> Option<String> {
    let said = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let stored = tracker_of(name, &said).map_or_else(Stored::default, kept);
    crate::integrations::layered(said, stored)(name)
}

/// The tracker whose kept sign-in can answer for `name`: the keyring is asked for nothing else.
fn tracker_of(name: &str, said: &impl Fn(&str) -> Option<String>) -> Option<Tracker> {
    if name == "ORCXIDE_LINEAR_API_KEY" {
        said(name).is_none().then_some(Tracker::Linear)
    } else if name.starts_with("ORCXIDE_JIRA_") {
        said("ORCXIDE_JIRA_API_TOKEN")
            .is_none()
            .then_some(Tracker::Jira)
    } else {
        None
    }
}

/// What the window keeps for a tracker, asked once.
fn kept(tracker: Tracker) -> Stored {
    static LINEAR: OnceLock<Stored> = OnceLock::new();
    static JIRA: OnceLock<Stored> = OnceLock::new();
    let once = match tracker {
        Tracker::Linear => &LINEAR,
        Tracker::Jira => &JIRA,
    };
    once.get_or_init(|| {
        // A test never reads what whoever runs it keeps.
        let Some(file) = crate::integrations::file_of_user().filter(|_| !cfg!(test)) else {
            return Stored::default();
        };
        let opened = crate::integrations::open(&file, &SecretTools::default(), &[tracker]);
        for (_, problem) in opened.unread {
            eprintln!(
                "{}",
                trf(
                    "Its token could not be read from the keyring: {}",
                    &[&problem]
                )
            );
        }
        opened.tokens
    })
    .clone()
}

fn specs() -> impl Iterator<Item = &'static Spec> {
    GROUPS.iter().flat_map(|group| group.iter())
}

/// The command whose words lead `words`, and how many of them they are.
fn find(words: &[&str]) -> Option<(&'static Spec, usize)> {
    specs()
        .flat_map(|spec| {
            std::iter::once(&spec.path)
                .chain(spec.aliases)
                .map(move |path| (spec, path.split(' ').collect::<Vec<_>>()))
        })
        .filter(|(_, path)| words.starts_with(path))
        .max_by_key(|(_, path)| path.len())
        .map(|(spec, path)| (spec, path.len()))
}

fn switch(spec: &Spec, flag: &str) -> bool {
    ["help", "json"].contains(&flag) || spec.switches.split(' ').any(|name| name == flag)
}

/// Whether each value of a flag that is given more than once is kept.
fn repeats(spec: &Spec, flag: &str) -> bool {
    let mail = [
        "to", "cc", "bcc", "attach", "ref", "add", "remove", "with", "without",
    ];
    [
        "label",
        "url",
        "key",
        "chat",
        "skill",
        "member",
        "file",
        "reference",
        "user-field",
    ]
    .contains(&flag)
        || (spec.path == "bot reply" && flag == "choice")
        || ((spec.path.starts_with("gmail ") || spec.path.starts_with("calendar "))
            && mail.contains(&flag))
}

/// The flags of what follows the words of a command, and the words that are no flags.
fn parse(spec: &Spec, words: &[&str]) -> (BTreeMap<String, Option<String>>, Vec<String>) {
    let mut flags = BTreeMap::new();
    let mut positionals = Vec::new();
    let mut words = words.iter().peekable();
    while let Some(word) = words.next() {
        let Some(flag) = word.strip_prefix("--") else {
            positionals.push((*word).to_owned());
            continue;
        };
        if let Some((name, value)) = flag.split_once('=') {
            flags.insert(name.to_owned(), Some(value.to_owned()));
            continue;
        }
        let value = (!switch(spec, flag))
            .then(|| words.next_if(|next| !next.starts_with("--")))
            .flatten()
            .map(|value| (*value).to_owned());
        // A flag that is given more than once, as --label, keeps all of its values.
        let value = match (flags.remove(flag), value) {
            (Some(Some(before)), Some(value)) if repeats(spec, flag) => {
                Some(format!("{before}{REPEATED}{value}"))
            }
            (_, value) => value,
        };
        flags.insert(flag.to_owned(), value);
    }
    (flags, positionals)
}

/// The flags of `words`, or why they are not those of the command.
pub fn call<'a>(spec: &Spec, here: &'a Path, words: &[&str]) -> Result<Call<'a>, Failure> {
    let (mut flags, mut positionals) = parse(spec, words);
    let allowed: Vec<&str> = spec.flags.split(' ').chain(["help", "json"]).collect();
    if let Some(unknown) = flags.keys().find(|f| !allowed.contains(&f.as_str())) {
        return Err(Failure::argument(format!(
            "Unknown flag --{unknown} for command: {}",
            spec.path
        ))
        .next(format!("Run `orcxide {} --help`.", spec.path)));
    }
    let many = spec
        .positional
        .last()
        .and_then(|name| name.strip_suffix("..."));
    if let Some(name) = many {
        let fixed = spec.positional.len() - 1;
        let rest = positionals.split_off(fixed.min(positionals.len()));
        let given = flags.remove(name).flatten();
        let all: Vec<String> = given.into_iter().chain(rest).collect();
        if !all.is_empty() {
            flags.insert(name.to_owned(), Some(all.join(&REPEATED.to_string())));
        }
    } else if let Some(extra) = positionals.get(spec.positional.len()) {
        return Err(Failure::argument(format!("Unexpected argument: {extra}")));
    }
    for (name, value) in spec.positional.iter().zip(positionals) {
        if flags.insert((*name).to_owned(), Some(value)).is_some() {
            return Err(Failure::argument(format!(
                "Pass <{name}> or --{name}, not both."
            )));
        }
    }
    Ok(Call { here, flags })
}

/// Whether the words are in a form that orcxide had before it had Orca's: words where Orca wants flags.
fn former(spec: &Spec, rest: &[&str]) -> bool {
    let (flags, positionals) = parse(spec, rest);
    // `agent send|read|wait ID` of before take the number of a terminal, which no session or request ID is.
    let numbered = ["agent send", "agent read", "agent wait"].contains(&spec.path)
        && positionals
            .first()
            .is_some_and(|first| terminal::number(first).is_some());
    !flags.contains_key("help")
        && (numbered
            || (positionals.len() > spec.positional.len()
                && !spec.positional.iter().any(|name| name.ends_with("...")))
            || rest.contains(&"--")
            || (spec.path == "terminal create" && flags.contains_key("cwd"))
            || (spec.path == "worktree set" && !flags.contains_key("worktree")))
}

/// Run `words` when they are one of these commands. A failure that was told as JSON has no message left.
pub fn run(words: &[String], here: &Path, out: &mut impl Write) -> Option<Result<(), String>> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    if let Some(text) = help(&words) {
        return Some(writeln!(out, "{text}").map_err(|error| error.to_string()));
    }
    let start = usize::from(words.first() == Some(&"--json"));
    let (spec, length) = find(&words[start..])?;
    let rest = &words[start + length..];
    if former(spec, rest) {
        return None;
    }
    let json = words.contains(&"--json");
    let done = call(spec, here, rest).and_then(|call| (spec.run)(&call));
    Some(answer(done, json, out))
}

fn answer(done: Result<Reply, Failure>, json: bool, out: &mut impl Write) -> Result<(), String> {
    let written = |error: std::io::Error| error.to_string();
    match done {
        Ok(reply) if json => {
            let envelope = json!({"id": "local", "ok": true, "result": reply.result,
                "_meta": {"runtimeId": null}});
            writeln!(out, "{envelope:#}").map_err(written)
        }
        Ok(reply) => writeln!(out, "{}", reply.text).map_err(written),
        Err(failure) if json => {
            let mut data = json!({"nextSteps": failure.next});
            if !failure.known_members.is_empty() {
                data["knownMembers"] = failure.known_members.into();
            }
            let envelope = json!({"id": "local", "ok": false,
                "error": {"code": failure.code, "message": failure.message, "data": data},
                "_meta": {"runtimeId": null}});
            writeln!(out, "{envelope:#}").map_err(written)?;
            Err(String::new())
        }
        Err(failure) => Err(failure.told()),
    }
}

/// The help of a command or of a group of them, when `words` ask for one of these.
fn help(words: &[&str]) -> Option<String> {
    let asked: Vec<&str> = match words {
        ["help", rest @ ..] => rest.to_vec(),
        _ if words.contains(&"--help") => words
            .iter()
            .take_while(|word| !word.starts_with("--"))
            .copied()
            .collect(),
        _ => return None,
    };
    if asked.is_empty() {
        return None;
    }
    let path = asked.join(" ");
    if let Some((spec, length)) = find(&asked)
        && length == asked.len()
    {
        return Some(command_help(spec));
    }
    let prefix = format!("{path} ");
    let members: Vec<&Spec> = specs().filter(|s| s.path.starts_with(&prefix)).collect();
    if members.is_empty() {
        return None;
    }
    let mut lines =
        format!("orcxide {path}\n\nUsage: orcxide {path} <command> [options]\n\nCommands:");
    for spec in members {
        let name = &spec.path[prefix.len()..];
        let _ = write!(lines, "\n  {name:<18} {}", spec.summary);
    }
    let _ = write!(
        lines,
        "\n\nRun `orcxide {path} <command> --help` for command-specific usage."
    );
    Some(lines)
}

fn command_help(spec: &Spec) -> String {
    let mut lines = format!(
        "orcxide {}\n\nUsage: orcxide {}\n\n{}\n\nOptions:",
        spec.path, spec.usage, spec.summary
    );
    for flag in ["help", "json"]
        .into_iter()
        .chain(spec.flags.split(' ').filter(|flag| !flag.is_empty()))
    {
        let _ = write!(lines, "\n  {}", flag_help(spec.path, flag));
    }
    for (title, list, before) in [("Notes", spec.notes, ""), ("Examples", spec.examples, "$ ")] {
        if !list.is_empty() {
            let _ = write!(lines, "\n\n{title}:");
            for line in list {
                let _ = write!(lines, "\n  {before}{line}");
            }
        }
    }
    lines
}

/// The flags that only the computer commands take.
fn computer_flag_help(flag: &str) -> Option<&'static str> {
    Some(match flag {
        "allow-system-shortcut" => {
            "--allow-system-shortcut Send a combination the desktop may take for itself"
        }
        "app" => "--app <name|pid:N>     App to act on",
        "click-count" => "--click-count <n>      Number of clicks",
        "mouse-button" => "--mouse-button <left|right|middle> Button",
        "modifiers" => "--modifiers <chord>    Keys held while clicking, such as ctrl+shift",
        "retry-request" => {
            "--retry-request <id>   Replay the send with this request ID; never sends twice"
        }
        "extension-id" => "--extension-id <id>    The extension",
        "element-index" => "--element-index <n>    Element of the last get-app-state",
        "query" => "--query <text>         List only what holds the text",
        "max-elements" => "--max-elements <n>     List no more elements than this",
        "text" => "--text <text>          Text",
        "enabled" => "--enabled <text>       Wait until a control with the text can be used",
        "window-title" => "--window-title <text>  Wait until a window with the title is there",
        "timeout" => "--timeout <ms>         How long to wait, at most 120000",
        "action" => "--action <name>        Secondary action of the element",
        "value" => "--value <text>         The value",
        "value-stdin" => "--value-stdin          Read the value from standard input",
        "no-screenshot" => "--no-screenshot        Take no picture of the window",
        "screenshot-format" => "--screenshot-format <png|jpeg> Format of the picture",
        "screenshot-scale" => "--screenshot-scale <n> Scale of the picture",
        "window-id" => "--window-id <id>       Window of the app, by the id of list-windows",
        "pages" => "--pages <n>            Pages to scroll",
        "restore-window" => "--restore-window       Give the window the focus first",
        "text-stdin" => "--text-stdin           Read the text from stdin",
        "window-index" => "--window-index <n>     Window of the app",
        "x" => "--x <x>                Across, within the window",
        "y" => "--y <y>                Down, within the window",
        "from-x" => "--from-x <x>           Start across",
        "from-y" => "--from-y <y>           Start down",
        "to-x" => "--to-x <x>             End across",
        "to-y" => "--to-y <y>             End down",
        _ => return None,
    })
}

/// The flags of the groups of commands that say some in their own words.
/// The flags of the commands of one group, where the general words do not fit them: the group, the flag, the help.
const GROUP_FLAGS: &[(&str, &str, &str)] = &[
    ("webhooks", "bot", "--bot <name>           The bot"),
    (
        "webhooks",
        "hook",
        "--hook <hook id>       The hook, as `webhooks list` shows it",
    ),
    (
        "webhooks",
        "call",
        "--call <call id>       The call to show, as `webhooks calls` lists it",
    ),
    (
        "webhooks",
        "on",
        "--on <trigger>         Filters to check instead of the hook's own",
    ),
    (
        "automations",
        "agent",
        "--agent <agent>        Agent in place of the bot's own: claude or codex, or bot for its own",
    ),
    (
        "automations",
        "model",
        "--model <id>           Model of that agent",
    ),
    (
        "automations",
        "effort",
        "--effort <level>       Reasoning effort; needs --model",
    ),
    (
        "agent",
        "agent",
        "--agent <id>           Agent, as `orcxide agent installed` shows it",
    ),
    (
        "automations",
        "prompt",
        "--prompt <text>        What a run tells the agent",
    ),
    (
        "automations",
        "provider",
        "--provider <agent>     Agent that runs it",
    ),
    (
        "automations",
        "trigger",
        "--trigger <preset|cron> hourly, daily, weekdays, weekly, a cron expression or an RRULE",
    ),
    (
        "automations",
        "schedule",
        "--schedule <cron>      The same as --trigger",
    ),
    (
        "automations",
        "time",
        "--time <HH:MM>         Time of a preset",
    ),
    (
        "automations",
        "day",
        "--day <0-6>            Day of the week of weekly, 0 is Sunday",
    ),
    (
        "automations",
        "on",
        "--on <event>           Run when this happens instead of at a time",
    ),
    (
        "automations",
        "once",
        "--once <time>          Run one time, then no more",
    ),
    (
        "automations",
        "by",
        "--by <time>            When a watched pull request is given up",
    ),
    (
        "automations",
        "bot",
        "--bot <selector>       The bot it belongs to",
    ),
    (
        "automations",
        "runs-in",
        "--runs-in <where>      Where a run happens",
    ),
    (
        "automations",
        "results-to",
        "--results-to <where>   Where the result of a run goes",
    ),
    (
        "automations",
        "precheck",
        "--precheck <command>   Run only when this command succeeds",
    ),
    (
        "automations",
        "workspace",
        "--workspace <selector> Worktree that the runs use",
    ),
    (
        "automations",
        "enabled",
        "--enabled              Schedule it",
    ),
    (
        "automations",
        "disabled",
        "--disabled             Keep it without scheduling it",
    ),
    (
        "automations",
        "reuse-session",
        "--reuse-session        Runs continue the same session",
    ),
    (
        "automations",
        "fresh-session",
        "--fresh-session        Each run starts a new session",
    ),
    (
        "automations",
        "missed-run-grace-minutes",
        "--missed-run-grace-minutes <n> How long a missed run is still made",
    ),
    (
        "automations",
        "pr",
        "--pr <number|url>      Pull request to watch",
    ),
    (
        "automations",
        "source",
        "--source <name>        Only the events of this source",
    ),
    (
        "automations",
        "run",
        "--run <id>             Run, as `automations runs` shows it",
    ),
    (
        "browser",
        "interactive",
        "--interactive          List only what can be pressed or filled",
    ),
    (
        "browser",
        "compact",
        "--compact              Leave out empty elements (nothing empty is listed)",
    ),
    (
        "browser",
        "depth",
        "--depth <n>            List elements nested no deeper than this",
    ),
    (
        "browser",
        "urls",
        "--urls                 Say the address of each link",
    ),
    (
        "browser",
        "delta",
        "--delta                Say only what changed since the snapshot before",
    ),
    (
        "browser",
        "full",
        "--full                 Say the whole listing",
    ),
    (
        "browser",
        "patterns",
        "--patterns <glob,...>  The addresses whose requests wait; all of them without it",
    ),
    (
        "terminal",
        "cursor",
        "--cursor <cursor>      Read the lines after this cursor, from `nextCursor` of an earlier read",
    ),
    (
        "automations",
        "cursor",
        "--cursor <cursor>      The next page",
    ),
    (
        "agent",
        "retry-request",
        "--retry-request <id>   Answer a send again without sending twice",
    ),
    (
        "agent",
        "request-id",
        "--request-id <id>      The request, as `agent send` printed it",
    ),
    (
        "file",
        "line",
        "--line <n>             Line to put the cursor on, from 1",
    ),
    (
        "file",
        "column",
        "--column <n>           Column on that line, from 1",
    ),
    ("file", "focus", "--focus                Go to the tab"),
    ("account", "agent", "--agent <agent>        claude or codex"),
    (
        "account",
        "account",
        "--account <name>       Account, as `account list` shows it",
    ),
    (
        "skills",
        "skill",
        "--skill <name>         Skill of orcxide (repeatable)",
    ),
    (
        "skills",
        "agent",
        "--agent <agent>        claude, codex or universal",
    ),
    (
        "skills",
        "local",
        "--local                The skills of this project",
    ),
    (
        "skills",
        "dry-run",
        "--dry-run              Print what would change and write nothing",
    ),
    (
        "plugin",
        "source",
        "--source <source>      What to install or add; may stand without the flag",
    ),
    ("plugin", "catalog", "--catalog <name|url>   The catalog"),
    (
        "plugin",
        "approve",
        "--approve <fingerprint> Agree to what was asked",
    ),
    (
        "plugin",
        "plugin",
        "--plugin <plugin-key>  Plugin; may stand without the flag",
    ),
    ("plugin", "path", "--path <dir>           Plugin folder"),
    (
        "repo",
        "browser-profile",
        "--browser-profile <id>  Profile of new browser tabs, or inherit",
    ),
    (
        "emulator",
        "device",
        "--device <id>          Serial or virtual device; else the attached one",
    ),
    (
        "emulator",
        "emulator",
        "--emulator <id>        The same as --device",
    ),
    (
        "emulator",
        "gpu",
        "--gpu <mode>           Renderer when a virtual device is started",
    ),
    ("emulator", "x", "--x <n>                Across, 0 to 1"),
    ("emulator", "y", "--y <n>                Down, 0 to 1"),
    (
        "emulator",
        "label",
        "--label <text>         Label of an element on screen",
    ),
    (
        "emulator",
        "gone",
        "--gone                 Wait until it is not on screen",
    ),
    (
        "emulator",
        "timeout-ms",
        "--timeout-ms <ms>      How long to wait",
    ),
    ("emulator", "text", "--text <text>          Text to type"),
    ("emulator", "key", "--key <key>            Keyboard key"),
    ("emulator", "name", "--name <name>          Hardware button"),
    ("emulator", "points", "--points <json>        Touch points"),
    (
        "emulator",
        "orientation",
        "--orientation <o>      How the device is turned",
    ),
    ("emulator", "url", "--url <url>            Address to open"),
    (
        "emulator",
        "out",
        "--out <path>           Where the PNG is saved",
    ),
    ("emulator", "path", "--path <path>          The .apk"),
    (
        "emulator",
        "reinstall",
        "--reinstall            Keep the data of the app that is there",
    ),
    (
        "emulator",
        "package",
        "--package <name>       Android package",
    ),
    (
        "emulator",
        "activity",
        "--activity <name>      Activity to start",
    ),
    (
        "emulator",
        "op",
        "--op <op>              grant, revoke or reset",
    ),
    (
        "emulator",
        "permission",
        "--permission <name>    Android permission",
    ),
    (
        "emulator",
        "lines",
        "--lines <n>            How many of the last lines",
    ),
    (
        "emulator",
        "command",
        "--command <cmd>        What the shell of the device runs",
    ),
    (
        "plugin",
        "dir",
        "--dir <dir>            Plugin folder; may stand without the flag",
    ),
    (
        "plugin",
        "template",
        "--template <template>  What the new plugin starts as",
    ),
    (
        "plugin",
        "name",
        "--name <display name>  Name of what the plugin brings",
    ),
];

fn group_flag_help(command: &str, flag: &str) -> Option<&'static str> {
    let group = command.split(' ').next()?;
    let found = GROUP_FLAGS
        .iter()
        .find(|(of, name, _)| *of == group && *name == flag);
    found.map(|(.., text)| *text)
}

fn own_flag_help(command: &str, flag: &str) -> Option<&'static str> {
    if command.starts_with("artifacts") || command == "agent launch" {
        misc_flag_help(flag)
    } else if command.starts_with("bot ") {
        bot_flag_help(flag)
    } else if command.starts_with("reference") {
        reference_flag_help(flag)
    } else if flag == "member" {
        Some(
            "--member <id-or-name>  Git repository member to include in a Multi-Repo Project workspace; repeat for several",
        )
    } else if command == "vm recipe doctor" {
        match flag {
            "recipe-id" => Some("--recipe-id <id>       The recipe of environmentRecipes"),
            "repo-path" => Some("--repo-path <path>     Local repo that contains orca.yaml"),
            "provision" => {
                Some("--provision            Run the recipe, check its result and clean up")
            }
            "connect" => Some("--connect              The same as --provision"),
            _ => None,
        }
    } else if command.starts_with("automations ") && flag == "item" {
        Some("--item <n>             The bot's item to link the automation to")
    } else if command.starts_with("automations ") && flag == "repo" {
        Some("--repo <selector>      Run in a new worktree of this project each time")
    } else if command.starts_with("repo ") && flag == "host" {
        Some("--host local           The host of the project: only this computer")
    } else if command == "terminal split" && flag == "direction" {
        Some("--direction <horizontal|vertical> Stack the panes, or put them side by side")
    } else if command == "agent send" && flag == "now" {
        Some("--now                  Steer the running turn instead of queueing behind it")
    } else {
        group_flag_help(command, flag)
    }
}

/// The flags of `agent launch` and `artifacts`.
fn misc_flag_help(flag: &str) -> Option<&'static str> {
    Some(match flag {
        "agent" => "--agent <id>           Agent to start, as `orcxide agent installed` shows it",
        "prompt" => "--prompt <text>        What the agent is to do",
        "model" => "--model <id>           Model of claude or codex",
        "effort" => "--effort <level>       Reasoning effort; needs --model",
        "surface" => {
            "--surface chat|terminal Start as a chat or in a terminal, instead of your setting"
        }
        "file" => "--file <file>          HTML or Markdown file",
        "cursor" => "--cursor <cursor>      The next page",
        "id" => "--id <id>              Artifact, as `artifacts list` shows it",
        _ => return None,
    })
}

/// The flags that the bot commands say in their own words.
fn bot_flag_help(flag: &str) -> Option<&'static str> {
    Some(match flag {
        "bot" => {
            "--bot <name>           The bot; the one of the chat the command is given in without it"
        }
        "agent" => "--agent <agent>        Agent the bot runs on",
        "model" => "--model <id|default>   Model of the agent",
        "effort" => "--effort <level>       Refused: orcxide keeps none",
        "all" => "--all                  Closed chats too",
        "chat" => "--chat <id>            Chat, as `orcxide bot chats` prints it (repeatable)",
        "focus" => "--focus                The tab is shown in any case",
        "fact" => "--fact <text>          The words of the fact, or its whole line",
        _ => return None,
    })
}

/// The flags that the reference commands say in their own words.
fn reference_flag_help(flag: &str) -> Option<&'static str> {
    Some(match flag {
        "key" => {
            "--key <key>            Key of a reference, as `reference list` shows it (repeatable)"
        }
        "url" => "--url <url>            Address of an issue or review (repeatable)",
        "reference-site" => "--reference-site <url> The Jira site of bare issue keys",
        "include-visual-layouts" => {
            "--include-visual-layouts Include tab and pane topology in JSON output"
        }
        "include-archived" => {
            "--include-archived     orcxide archives no workspace, so it changes nothing"
        }
        _ => return None,
    })
}

/// The flags of how a run of an automation is started.
fn automation_flag_help(flag: &str) -> Option<&'static str> {
    Some(match flag {
        "extra-agent-args" => "--extra-agent-args <args> Arguments added on each fresh run",
        "precheck-timeout" => {
            "--precheck-timeout <seconds> Time limit of the precheck (default 60)"
        }
        "setup" => "--setup <run|skip>     Whether each new worktree runs the setup script",
        "timezone" => "--timezone <zone>      Time zone the schedule is read in",
        "workspace-mode" => "--workspace-mode <mode> existing or new-per-run",
        _ => return None,
    })
}

fn flag_help(command: &str, flag: &str) -> String {
    if let Some(text) = own_flag_help(command, flag) {
        return text.to_owned();
    }
    if command.starts_with("orchestration")
        && let Some(text) = crate::cli::orchestration::flag_help(flag)
    {
        return text.to_owned();
    }
    let text = match flag {
        "all" => "--all                  Apply to every terminal of the workspace",
        "base-branch" => "--base-branch <ref>    Base branch/ref to create the worktree from",
        "branch" => "--branch <name>        Git branch name for the new worktree",
        "command" => "--command <text>       Command to run in the terminal on startup",
        "comment" => "--comment <text>       Comment stored in Orca metadata",
        "delete-branch" => "--delete-branch        Attempt safe deletion of the local branch",
        "display-name" => "--display-name <name>  Override the Orca display name",
        "force" if command != "worktree rm" => {
            "--force                Confirm that what is named is lost"
        }
        "enter" => "--enter                Append Enter after sending text",
        "for" => "--for exit|tui-idle    Wait condition to satisfy",
        "force" => "--force                Force worktree removal when supported",
        "help" => "--help                 Show this help message",
        "interrupt" => "--interrupt            Send as an interrupt-style input when supported",
        "json" => "--json                 Emit machine-readable JSON",
        "kind" => "--kind <kind>          Project kind: git or folder",
        "limit" => "--limit <n>            Maximum number of rows to return",
        "name" => "--name <name>          Name for the new worktree or automation",
        "path" => "--path <path>          Path argument for the command",
        "query" => "--query <text>        Search text for matching refs",
        "ref" => "--ref <ref>            Base ref to persist for the repo",
        "repo" => {
            "--repo <selector>      Repo selector such as id:<id>, name:<name>, or path:<path>"
        }
        "run-hooks" => "--run-hooks            Run repository hooks for this command",
        "screen" => {
            "--screen               Read the rendered screen instead of the accumulated output"
        }
        "terminal" => "--terminal <handle>  Runtime-issued terminal handle",
        "text" => "--text <text>          Text payload to send or type",
        "timeout-ms" => "--timeout-ms <ms>     Maximum wait time before timing out",
        "amount" => "--amount <pixels>      Scroll distance in pixels",
        "direction" if command.starts_with("computer") => {
            "--direction <up|down|left|right> Scroll direction"
        }
        "direction" => "--direction <up|down>  Scroll direction",
        "element" => "--element <ref|selector> Element ref from snapshot, or a selector",
        "expression" => "--expression <js>      JavaScript to evaluate",
        "files" => "--files <path,...>     Files to upload",
        "fn" => "--fn <js>              JavaScript condition to wait for",
        "format" => "--format <png|jpeg>    Image format",
        "from" => "--from <ref|selector>  Element to drag from",
        "index" => "--index <n>            Tab index from tab list",
        "input" => "--input <text>         Text to type",
        "key" if command.starts_with("jira") => "--key <key>            Jira issue key",
        "key" => "--key <name>           Key name",
        "load" => "--load <state>         Load state to wait for",
        "page" => "--page <id>            Browser tab page id",
        "selector" => "--selector <css|xpath> Element selector",
        "state" if command.starts_with("linear") => "--state <name|id>      Workflow state",
        "state" => "--state <hidden|visible> Selector state",
        "timeout" => "--timeout <ms>         Maximum wait time",
        "to" if command.starts_with("browser") => "--to <ref|selector>    Element to drag to",
        "to" => "--to <value>           New value",
        "url" => "--url <url>            Address",
        "value" => "--value <text>         Value",
        "assignee" => "--assignee me|<userId> Who the issue is assigned to",
        "body" => "--body <text>          Comment or issue body",
        "body-file" => "--body-file <path|->   Read the body from a file or stdin",
        "comments" => "--comments             Include the comments",
        "due-date" => "--due-date <yyyy-mm-dd> Due date",
        "estimate" => "--estimate <number>    Estimate",
        "fields-json" => "--fields-json <json>   More fields of the issue, as a JSON object",
        "filter" => "--filter <name>        Which issues to list",
        "jql" => "--jql <jql>            Jira query",
        "id" => "--id <id>              Linear issue key, id or URL",
        "label" => "--label <name>         Label (repeatable)",
        "me" => "--me                   Assign to you",
        "parent" => "--parent <id>          Parent Linear issue key, id or URL",
        "priority" => "--priority <level>     none, low, medium, high or urgent",
        "project" => "--project <idOrKey>    Project",
        "reply-to" => "--reply-to <id>        Comment id to reply to",
        "team" => "--team <key|id>        Linear team",
        "title" => "--title <text>         Title",
        "to-id" => "--to-id <id>           Id of what to set",
        "type" => "--type <id>            Jira issue type id",
        "workspace-status" => {
            "--workspace-status <id> Board status id (todo, in-progress, in-review, completed)"
        }
        "worktree" => {
            "--worktree <selector>  Worktree selector such as id:<repo-id>::<path>, path:<path>, branch:<branch>, name:<name>, issue:<number>, active, or current"
        }
        _ => {
            return computer_flag_help(flag)
                .or_else(|| automation_flag_help(flag))
                .map_or_else(|| format!("--{flag} ({command})"), str::to_owned);
        }
    };
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(words: &[&str]) -> Vec<String> {
        words.iter().map(|&word| word.to_owned()).collect()
    }

    fn said(list: &[&str]) -> (Option<Result<(), String>>, String) {
        let mut out = Vec::new();
        let done = run(&words(list), Path::new("/"), &mut out);
        (done, String::from_utf8(out).expect("text"))
    }

    #[test]
    fn the_help_says_what_the_flags_of_the_commands_are_for() {
        let added = [
            crate::cli::accounts::SPECS,
            crate::cli::agent::conversations::SPECS,
            crate::cli::automation::orca::SPECS,
            crate::cli::files::SPECS,
            crate::cli::plugin::SPECS,
            crate::cli::emulator::SPECS,
            crate::cli::vm::SPECS,
        ];
        let bundled = specs().filter(|spec| spec.path == "skills update");
        for spec in added.into_iter().flatten().chain(bundled) {
            for flag in spec.flags.split(' ').filter(|flag| !flag.is_empty()) {
                let said = flag_help(spec.path, flag);
                assert!(!said.ends_with(&format!("({})", spec.path)), "{said}");
            }
        }
    }

    #[test]
    fn flags_are_read_as_orca_reads_them() {
        let (spec, length) = find(&["worktree", "delete", "x"]).expect("an alias");
        assert_eq!((spec.path, length), ("worktree rm", 2));
        let call = call(
            spec,
            Path::new("/"),
            &["--worktree=path:/a", "--force", "--json"],
        )
        .expect("flags");
        assert_eq!(call.required("worktree"), Ok("path:/a"));
        assert!(call.has("force") && call.optional("force").is_none());
        assert_eq!(
            call.required("repo").map_err(|f| f.message),
            Err("Missing required --repo".to_owned())
        );
    }

    #[test]
    fn what_orcxide_took_before_is_left_to_it() {
        assert!(said(&["worktree", "remove", "/a", "--force"]).0.is_none());
        assert!(said(&["worktree", "create", "repo", "name"]).0.is_none());
        assert!(said(&["worktree", "set", "--comment", "x"]).0.is_none());
        assert!(said(&["repo", "add", "/a"]).0.is_none());
        assert!(said(&["diagnostics"]).0.is_none());
    }

    #[test]
    fn help_and_refusals_are_told() {
        let (done, text) = said(&["worktree", "rm", "--help"]);
        assert_eq!(done, Some(Ok(())));
        assert!(text.starts_with("orcxide worktree rm\n\nUsage: orcxide worktree rm --worktree"));
        assert!(text.contains("--delete-branch"));
        let (_, group) = said(&["help", "repo"]);
        assert!(group.contains("  search-refs        Search branch/tag refs within a repo"));
        let (done, _) = said(&["repo", "show", "--nope"]);
        let message = done.expect("a command").expect_err("refused");
        assert!(message.starts_with("Unknown flag --nope for command: repo show\nNext step:"));
        let (done, text) = said(&["repo", "show", "--json"]);
        assert_eq!(done, Some(Err(String::new())));
        let envelope: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(envelope["ok"], false);
        assert_eq!(envelope["error"]["code"], "invalid_argument");
    }

    /// `.cargo/config.toml` runs the tests through `scripts/run-isolated-tests.sh`.
    #[test]
    fn the_tests_have_a_home_a_daemon_and_a_shell_of_their_own() {
        let temporary = std::env::temp_dir();
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        assert!(home.is_some_and(|home| home.starts_with(&temporary)));
        let runtime = orcxide_protocol::runtime_directory().expect("a directory");
        assert!(runtime.path().starts_with(&temporary), "{runtime:?}");
        assert_eq!(std::env::var("SHELL").as_deref(), Ok("/bin/sh"));
    }
}
