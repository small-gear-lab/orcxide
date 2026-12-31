//! What an agent is doing, as its hooks and its end tell it, through one small file for each.

use crate::i18n::trf;
use crate::outcome::{self, Outcome};
use crate::subagents::others;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The variable that names the file of the agent in whose terminal a hook runs.
pub const FILE_VARIABLE: &str = orcxide_protocol::STATUS_VARIABLE;

/// The same file for what an agent of a chat without a terminal runs: its hooks are not to report, so they do not
/// get `FILE_VARIABLE`, but the commands that the agent runs still have to tell which chat they come from.
pub const CHAT_VARIABLE: &str = "ORCXIDE_CHAT";

/// The status file of the chat or the terminal that this command was run from.
pub fn own_file() -> Option<std::ffi::OsString> {
    let set = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    set(FILE_VARIABLE).or_else(|| set(CHAT_VARIABLE))
}
/// The variable that names the agent a terminal was opened for.
pub const AGENT_VARIABLE: &str = "ORCXIDE_AGENT";

/// In the order of how much the user is wanted: the last one counts for a workspace with several agents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// It runs; the agent does not say more.
    #[default]
    Running,
    Done,
    Working,
    Failed,
    /// It asks something.
    Waiting,
}

impl Status {
    pub fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        match (words.next()?, words.next()) {
            ("running", None) => Some(Self::Running),
            ("working", None) => Some(Self::Working),
            ("waiting", None) => Some(Self::Waiting),
            ("done", None) | ("exited", Some("0")) => Some(Self::Done),
            ("exited", Some(_)) => Some(Self::Failed),
            _ => None,
        }
    }

    pub fn read(file: &Path) -> Option<Self> {
        Self::parse(&fs::read_to_string(file).ok()?)
    }
}

/// `orcxide hook STATE [CODE]`: write what a hook of an agent says.
pub fn report(file: &Path, words: &[String]) -> io::Result<()> {
    // `done failed` and `done cancelled` also say how the turn ended.
    let ending = match words {
        [state, ending] if state == "done" => Outcome::parse(ending),
        _ => None,
    };
    let words = if ending.is_some() { &words[..1] } else { words };
    let text = words.join(" ");
    if Status::parse(&text).is_none() {
        return Err(io::Error::other(trf(
            "{} is not a status",
            &[&format!("{text:?}")],
        )));
    }
    // Before the status, which is what is watched.
    match ending {
        Some(ending) => outcome::keep(file, ending)?,
        // A second report of the same end says nothing against the first.
        None if text != "done" => outcome::forget(file)?,
        None => {}
    }
    let beside = file.with_extension("new");
    fs::write(&beside, text)?;
    fs::rename(beside, file)
}

/// How long the word of a hook stands against what a program reports by a sequence in its terminal.
const HOOK_HOLDS: Duration = Duration::from_mins(2);

fn hooked_file(file: &Path) -> PathBuf {
    file.with_extension("hooked")
}

/// Keep that a hook of an agent has just said something of this status.
pub fn heard_hook(file: &Path) -> io::Result<()> {
    fs::write(hooked_file(file), "")
}

/// Whether what a program reports by a sequence as `word` yields to the hooks, as in Orca: they win while they
/// speak. Silent for two minutes, they have left the state; a finished turn is silent by design, so only new work
/// takes its place.
pub fn hooks_hold(file: &Path, word: &str, now: SystemTime) -> bool {
    let Ok(heard) = fs::metadata(hooked_file(file)).and_then(|data| data.modified()) else {
        return false;
    };
    let silent = now.duration_since(heard).unwrap_or_default() >= HOOK_HOLDS;
    !silent || (Status::read(file) == Some(Status::Done) && !matches!(word, "working" | "waiting"))
}

/// `orcxide hook from AGENT EVENT`: write what an event of an agent means, if it means anything.
pub fn report_hook(file: &Path, agent: &str, event: &str, input: &str) -> io::Result<()> {
    let payload: serde_json::Value = serde_json::from_str(input).unwrap_or_default();
    heard_hook(file)?;
    if matches!(
        agent,
        "claude" | "openclaude" | "codex" | "pi" | "omp" | "prime-agent"
    ) {
        crate::subagents::keep(file, agent, event, input)?;
    }
    let sifted = others::sift(file, agent, event, &payload)?;
    if let others::Sifted::Child(said) = sifted {
        return said.map_or(Ok(()), |words| report(file, &words));
    }
    let Some(mut state) = crate::hook_events::state(agent, event, &payload) else {
        return Ok(());
    };
    if agent == "claude" {
        state = crate::monitoring::keep(file, event, &payload, state)?;
    }
    let approves = std::env::var_os(orcxide_core::AUTO_APPROVES).is_some();
    if crate::hook_events::approved_by_itself(agent, &payload, approves) {
        state = "working";
    }
    let mut words = vec![state.to_owned()];
    if sifted == others::Sifted::Own {
        report_session(file, agent, input)?;
    }
    if matches!(agent, "claude" | "codex") {
        words = report_question(file, input, words)?;
    }
    if let Some(state) = words.first() {
        crate::said::keep(file, state, input)?;
    }
    if words == ["done"]
        && let Some(ending) = Outcome::of_event(event, &payload)
    {
        words.push(ending.word().to_owned());
    }
    others::hold(file, agent, &mut words)?;
    report(file, &words)
}

/// The id of the conversation that reports in `status_file`.
pub fn conversation(status_file: &Path) -> Option<String> {
    let said = std::fs::read_to_string(session_file(status_file)).ok()?;
    Some(said.trim().to_owned()).filter(|id| !id.is_empty())
}

/// Where the id of the conversation of an agent is kept, beside its status.
pub fn session_file(file: &Path) -> PathBuf {
    file.with_extension("session")
}

/// Where the question an agent asks is kept while it waits, beside its status.
pub fn question_file(file: &Path) -> PathBuf {
    file.with_extension("ask")
}

/// Where what an agent asks permission for is kept while it waits, beside its status.
pub fn permission_file(file: &Path) -> PathBuf {
    file.with_extension("permission")
}

/// Keep the question from what Claude Code gives the hook before `AskUserQuestion`, and say that it waits; no hook of
/// its own tells that. Keep also what a `PermissionRequest` hook is given. What a later hook says, `words`, means that
/// it went on.
pub fn report_question(file: &Path, input: &str, words: Vec<String>) -> io::Result<Vec<String>> {
    let value: serde_json::Value = serde_json::from_str(input).unwrap_or_default();
    let field = |name| value.get(name).and_then(serde_json::Value::as_str);
    if field("hook_event_name") == Some("PreToolUse")
        && field("tool_name") == Some("AskUserQuestion")
    {
        let asked = value.get("tool_input").cloned().unwrap_or_default();
        fs::write(question_file(file), asked.to_string())?;
        return Ok(vec!["waiting".to_owned()]);
    }
    // A question has its own card.
    if field("hook_event_name") == Some("PermissionRequest")
        && field("tool_name").is_some_and(|tool| tool != "AskUserQuestion")
    {
        // The chat reads it while the hook writes.
        let beside = file.with_extension("asking");
        fs::write(&beside, input)?;
        fs::rename(beside, permission_file(file))?;
    }
    if words.first().is_some_and(|word| word != "waiting") {
        for kept in [question_file(file), permission_file(file)] {
            match fs::remove_file(kept) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
    }
    Ok(words)
}

/// Keep the id of the conversation from what `agent` gives its hooks as JSON.
pub fn report_session(file: &Path, agent: &str, input: &str) -> io::Result<()> {
    let value: serde_json::Value = serde_json::from_str(input).unwrap_or_default();
    if let Some(path) = value
        .get("transcript_path")
        .and_then(serde_json::Value::as_str)
    {
        fs::write(file.with_extension("transcript"), path)?;
    }
    let id = crate::hook_events::conversation(agent, &value);
    id.map_or(Ok(()), |id| keep_session(file, agent, id))
}

/// Whether the user refused what Claude Code asked for. No hook tells that: the conversation says that the request
/// was interrupted, and nothing was answered since.
pub fn refused(file: &Path) -> bool {
    let end = || -> io::Result<String> {
        let path = fs::read_to_string(file.with_extension("transcript"))?;
        crate::said::transcript_end(Path::new(path.trim()))
    };
    end().is_ok_and(|text| {
        text.lines()
            .rev()
            .find_map(|line| {
                if line.contains("[Request interrupted by user") {
                    Some(true)
                } else {
                    line.contains("\"type\":\"assistant\"").then_some(false)
                }
            })
            .unwrap_or(false)
    })
}

/// Whether the user interrupted the turn that the status file still tells as running. Claude Code runs no hook then:
/// the conversation, written after the status, ends with the note of the interruption.
pub fn interrupted(file: &Path) -> bool {
    let modified = |file: &Path| fs::metadata(file).and_then(|m| m.modified());
    let Ok(path) = fs::read_to_string(file.with_extension("transcript")) else {
        return false;
    };
    let path = Path::new(path.trim());
    let later = matches!((modified(path), modified(file)), (Ok(said), Ok(told)) if said > told);
    later && crate::said::transcript_end(path).is_ok_and(|text| ends_interrupted(&text))
}

/// Whether the last message of a conversation of Claude Code is its note of an interruption.
fn ends_interrupted(transcript: &str) -> bool {
    let last = transcript.lines().rev().find_map(|line| {
        let entry: serde_json::Value = serde_json::from_str(line).ok()?;
        matches!(entry.get("type")?.as_str()?, "user" | "assistant").then_some(entry)
    });
    let Some(content) = last.as_ref().and_then(|e| e.get("message")?.get("content")) else {
        return false;
    };
    let text = content
        .as_str()
        .or_else(|| content.get(0)?.get("text")?.as_str());
    text.is_some_and(|text| text.starts_with("[Request interrupted by user"))
}

/// The same from what Codex tells its `notify` command.
pub fn report_thread(file: &Path, payload: &str) -> io::Result<()> {
    let value: serde_json::Value = serde_json::from_str(payload).unwrap_or_default();
    match value.get("thread-id").and_then(serde_json::Value::as_str) {
        // It becomes an argument of a command.
        Some(id) if !id.is_empty() && !id.starts_with('-') => keep_session(file, "codex", id),
        _ => Ok(()),
    }
}

/// Keep which conversation `agent` is in.
pub fn keep_session(file: &Path, agent: &str, id: &str) -> io::Result<()> {
    fs::write(session_file(file), id)?;
    fs::write(file.with_extension("agent"), agent)
}

/// Where the limits an agent told of are kept, beside its status.
pub fn limits_file(file: &Path) -> PathBuf {
    file.with_extension("limits")
}

/// Keep the limits from what Claude Code gives its status line.
pub fn report_limits(file: &Path, input: &str) -> io::Result<()> {
    let value: serde_json::Value = serde_json::from_str(input).unwrap_or_default();
    value.get("rate_limits").map_or(Ok(()), |limits| {
        fs::write(limits_file(file), limits.to_string())
    })
}

/// The status line of the user: that of the nearest of these settings files that has one.
pub fn status_line(files: &[PathBuf]) -> Option<serde_json::Value> {
    files.iter().find_map(|file| {
        let text = fs::read_to_string(file).ok()?;
        let settings: serde_json::Value = serde_json::from_str(&text).ok()?;
        settings.get("statusLine").cloned()
    })
}

pub fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// The settings that make Claude Code report through `program`; they add to the settings of the user. The status line
/// of the user, when there is one, is shown as before: it is run by ours, which only looks at what it is given.
pub fn claude_settings(program: &str, status_line: Option<serde_json::Value>) -> String {
    let quoted = quote(program);
    let mut line = status_line.unwrap_or_else(|| serde_json::json!({ "type": "command" }));
    let theirs = line
        .get("command")
        .and_then(serde_json::Value::as_str)
        .map_or_default(|command| format!(" {}", quote(command)));
    line["command"] = format!("{quoted} hook statusline{theirs}").into();
    let told = |state: &str| format!("{quoted} hook {state}");
    let mut hooks = claude_hooks(told);
    // Waits while a coordinator of orchestration may answer; Claude Code shows its dialog meanwhile.
    hooks["PermissionRequest"] = serde_json::json!([{ "matcher": "*", "hooks": [
        { "type": "command", "command": told("approval"), "timeout": 130 }] }]);
    // What arrived for a Home Chat before it was cleared is not read after.
    hooks["SessionStart"] = serde_json::json!([{ "matcher": "clear", "hooks": [
        { "type": "command", "command": told("cleared") }] }]);
    serde_json::json!({ "statusLine": line, "hooks": hooks }).to_string()
}

/// The hooks of Claude Code, each running what `command` gives for the state it tells.
pub fn claude_hooks(command: impl Fn(&str) -> String) -> serde_json::Value {
    let hook = |state: &str, matcher: &str| {
        serde_json::json!([{
            "matcher": matcher,
            "hooks": [{ "type": "command", "command": command(state) }],
        }])
    };
    serde_json::json!({
        "UserPromptSubmit": hook("working", ""),
        "PreToolUse": hook("working", "*"),
        "PostToolUse": hook("working", "*"),
        "Notification": hook("waiting", "permission_prompt"),
        "Stop": hook("done", ""),
    })
}

/// The `notify` command in the configuration of Codex, when the user set one.
pub fn codex_notify(config: &Path) -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct Codex {
        #[serde(default)]
        notify: Vec<String>,
    }
    fs::read_to_string(config)
        .ok()
        .and_then(|text| toml::from_str::<Codex>(&text).ok())
        .map_or_default(|codex| codex.notify)
}

/// The override that makes one run of Codex tell `program` when a turn ends, which then runs `theirs`.
pub fn codex_notify_override(program: &str, theirs: &[String]) -> String {
    let mut command = vec![program.to_owned(), "hook".to_owned(), "codex".to_owned()];
    command.push(serde_json::json!(theirs).to_string());
    // A JSON array of strings is also one of TOML.
    format!("notify={}", serde_json::json!(command))
}

/// The hooks of one run of Codex that report to `program`, as overrides of its configuration. Codex runs them once
/// the user has trusted them with `/hooks`; until then only the end of a turn is heard, from `notify`.
pub fn codex_hook_overrides(program: &str) -> Vec<String> {
    codex_hooks(|state| format!("{} hook {state}", quote(program)))
}

/// The same hooks of Codex, each running what `command` gives for the state it tells.
pub fn codex_hooks(command: impl Fn(&str) -> String) -> Vec<String> {
    [
        ("UserPromptSubmit", "working"),
        ("PostToolUse", "working"),
        ("PermissionRequest", "waiting"),
        ("Stop", "done"),
        ("Interrupt", "done"),
    ]
    .into_iter()
    .flat_map(|(event, state)| {
        // A JSON string is also one of TOML.
        let command = serde_json::json!(command(state));
        let hook = format!("hooks.{event}=[{{hooks=[{{type=\"command\",command={command}}}]}}]");
        ["-c".to_owned(), hook]
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_hold_what_a_program_reports_until_they_fall_silent() {
        let file = std::env::temp_dir().join(format!("orcxide-hooked-{}", std::process::id()));
        report(&file, &["working".to_owned()]).expect("write");
        let now = SystemTime::now();
        assert!(!hooks_hold(&file, "done", now));
        heard_hook(&file).expect("heard");
        assert!(hooks_hold(&file, "done", now));
        let later = now + HOOK_HOLDS + Duration::from_secs(1);
        assert!(!hooks_hold(&file, "done", later));
        report(&file, &["done".to_owned()]).expect("write");
        assert!(hooks_hold(&file, "running", later));
        assert!(!hooks_hold(&file, "working", later));
        let _ = fs::remove_file(hooked_file(&file));
        let _ = fs::remove_file(&file);
    }

    #[test]
    fn a_refused_request_is_read_from_the_conversation() {
        let directory =
            std::env::temp_dir().join(format!("orcxide-refused-{}", std::process::id()));
        fs::create_dir_all(&directory).expect("directory");
        let (status, transcript) = (directory.join("t.status"), directory.join("s.jsonl"));
        assert!(!refused(&status));
        let input = serde_json::json!({ "transcript_path": transcript }).to_string();
        report_session(&status, "claude", &input).expect("kept");
        let asked = "{\"type\":\"assistant\"}\n";
        fs::write(&transcript, asked).expect("write");
        assert!(!refused(&status));
        let no = "{\"type\":\"user\",\"text\":\"[Request interrupted by user for tool use]\"}\n{\"type\":\"other\"}\n";
        fs::write(&transcript, format!("{asked}{no}")).expect("write");
        assert!(refused(&status));
        fs::write(&transcript, format!("{asked}{no}{asked}")).expect("write");
        assert!(!refused(&status));
        fs::remove_dir_all(&directory).expect("remove");
    }

    #[test]
    fn codex_is_given_hooks_that_report() {
        let given = codex_hook_overrides("/opt/o x/orcxide");
        assert_eq!(given.len(), 10);
        for pair in given.chunks(2) {
            assert_eq!(pair[0], "-c");
            toml::from_str::<toml::Table>(&pair[1]).expect("TOML");
        }
        assert!(given[5].starts_with("hooks.PermissionRequest="));
        assert!(given[5].contains("'/opt/o x/orcxide' hook waiting"));
    }

    #[test]
    fn a_question_is_kept_until_a_hook_says_that_the_agent_went_on() {
        let file = std::env::temp_dir().join(format!("orcxide-ask-{}", std::process::id()));
        let say = |input: &str, word: &str| {
            report_question(&file, input, vec![word.to_owned()]).expect("write")
        };
        let asks = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[]}}"#;
        assert_eq!(say(asks, "working"), ["waiting"]);
        assert_eq!(say("{}", "waiting"), ["waiting"]);
        assert_eq!(
            fs::read_to_string(question_file(&file)).expect("read"),
            r#"{"questions":[]}"#
        );
        let answered = r#"{"hook_event_name":"PostToolUse","tool_name":"AskUserQuestion"}"#;
        assert_eq!(say(answered, "working"), ["working"]);
        assert!(!question_file(&file).exists());
    }

    #[test]
    fn an_event_of_an_agent_is_written_as_a_status() {
        let file = std::env::temp_dir().join(format!("orcxide-event-{}", std::process::id()));
        report_hook(&file, "gemini", "BeforeAgent", "").expect("write");
        assert_eq!(Status::read(&file), Some(Status::Working));
        // What says nothing changes nothing.
        report_hook(&file, "gemini", "PreCompress", "{}").expect("ignored");
        assert_eq!(Status::read(&file), Some(Status::Working));
        let asks =
            r#"{"tool_name":"AskUserQuestion","hook_event_name":"PreToolUse","tool_input":{}}"#;
        report_hook(&file, "claude", "PreToolUse", asks).expect("write");
        assert_eq!(Status::read(&file), Some(Status::Waiting));
        assert!(question_file(&file).exists());
        let _ = fs::remove_file(&file);
        let _ = fs::remove_file(question_file(&file));
    }

    #[test]
    fn what_hooks_write_is_read_back() {
        let file = std::env::temp_dir().join(format!("orcxide-status-{}", std::process::id()));
        report(&file, &["waiting".to_owned()]).expect("write");
        assert_eq!(Status::read(&file), Some(Status::Waiting));
        report(&file, &["exited".to_owned(), "2".to_owned()]).expect("write");
        assert_eq!(Status::read(&file), Some(Status::Failed));
        assert!(report(&file, &["dancing".to_owned()]).is_err());
        let _ = fs::remove_file(&file);
        assert_eq!(Status::read(&file), None);
    }

    #[test]
    fn the_id_of_the_conversation_is_taken_from_the_input_of_a_hook() {
        let file = std::env::temp_dir().join(format!("orcxide-hook-{}", std::process::id()));
        report_session(&file, "claude", "{\"session_id\":\"abc\",\"other\":1}").expect("write");
        report_session(&file, "claude", "not json").expect("ignored");
        report_session(&file, "claude", "{\"session_id\":\"--x\"}").expect("ignored");
        assert_eq!(
            fs::read_to_string(session_file(&file)).expect("read"),
            "abc"
        );
        let _ = fs::remove_file(session_file(&file));
    }

    #[test]
    fn the_status_line_of_the_user_is_kept() {
        let theirs = serde_json::json!({"type": "command", "command": "mine -a", "padding": 0});
        let settings: serde_json::Value =
            serde_json::from_str(&claude_settings("o", Some(theirs))).expect("json");
        assert_eq!(
            settings["statusLine"]["command"],
            "'o' hook statusline 'mine -a'"
        );
        assert_eq!(settings["statusLine"]["padding"], 0);
    }

    #[test]
    fn the_notify_command_of_the_user_is_handed_on() {
        let file = std::env::temp_dir().join(format!("orcxide-codex-{}", std::process::id()));
        fs::write(&file, "model = \"m\"\nnotify = [\"say\", \"a b\"]\n").expect("write");
        let theirs = codex_notify(&file);
        assert_eq!(theirs, ["say", "a b"]);
        let line = codex_notify_override("o", &theirs);
        assert_eq!(line, r#"notify=["o","hook","codex","[\"say\",\"a b\"]"]"#);
        let _ = fs::remove_file(&file);
        assert_eq!(codex_notify(&file), [] as [String; 0]);
    }

    #[test]
    fn a_program_with_a_quote_in_its_path_stays_one_word() {
        let settings = claude_settings("/a'b/orcxide", None);
        assert!(
            settings.contains(r"'/a'\\''b/orcxide' hook waiting"),
            "{settings}"
        );
    }

    #[test]
    fn an_interruption_that_no_hook_tells_is_read_from_the_conversation() {
        let note = r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#;
        let asked = r#"{"type":"user","message":{"content":"go on"}}"#;
        let about = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"It says [Request interrupted by user]"}]}}"#;
        let other = r#"{"type":"system"}"#;
        assert!(ends_interrupted(&format!("{asked}\n{note}\n{other}\n")));
        assert!(!ends_interrupted(&format!("{note}\n{asked}\n")));
        assert!(!ends_interrupted(about));
        assert!(!ends_interrupted(""));
    }
}
