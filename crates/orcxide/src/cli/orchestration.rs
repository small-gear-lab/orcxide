//! `orcxide orchestration ...`: an agent that coordinates hands tasks to other agents and collects what they did.

use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::agent::{self, Context};
use super::automation::store;
use super::usage;
use crate::automations::Store;

const FILE: &str = "orchestration.json";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Status {
    #[default]
    Pending,
    Dispatched,
    Done,
    Failed,
}

impl Status {
    const fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Dispatched => "dispatched",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}

/// A decision that the task waits for.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Question {
    text: String,
    answer: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Task {
    id: u64,
    title: String,
    spec: String,
    /// Tasks that have to be done first.
    after: Vec<u64>,
    status: Status,
    /// The terminal of the agent that has it.
    terminal: Option<u64>,
    /// What the worker said when it ended.
    result: Option<String>,
    questions: Vec<Question>,
    /// The folder of the bot that handed it out.
    #[serde(default)]
    bot: Option<String>,
}

impl Task {
    fn open_question(&self) -> Option<&str> {
        self.questions
            .iter()
            .find(|q| q.answer.is_none())
            .map(|q| q.text.as_str())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Tasks {
    last: u64,
    tasks: Vec<Task>,
}

impl Tasks {
    fn get(&mut self, id: u64) -> Result<&mut Task, String> {
        self.tasks
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| format!("there is no task {id}"))
    }
}

fn change<T>(
    store: &Store,
    act: impl FnOnce(&mut Tasks) -> Result<T, String>,
) -> Result<T, String> {
    let _held = store.lock()?;
    let mut tasks: Tasks = store.read(FILE)?;
    let answer = act(&mut tasks)?;
    store.write(FILE, &tasks)?;
    Ok(answer)
}

fn task(store: &Store, id: u64) -> Result<Task, String> {
    store.read::<Tasks>(FILE)?.get(id).cloned()
}

fn number(word: &str) -> Result<u64, String> {
    word.parse()
        .map_err(|_| format!("{word:?} is not the number of a task"))
}

/// What the worker is told.
fn brief(task: &Task, before: &[Task]) -> String {
    let id = task.id;
    let mut text = format!(
        "You are a worker of an orchestration. Your task {id}: {}\n\n{}\n",
        task.title, task.spec
    );
    for done in before {
        let result = done.result.as_deref().unwrap_or("done");
        // Writing to a string does not fail.
        let _ = writeln!(
            text,
            "\nResult of task {} ({}): {result}",
            done.id, done.title
        );
    }
    for question in &task.questions {
        if let Some(answer) = &question.answer {
            let _ = writeln!(text, "\nDecided: {} -> {answer}", question.text);
        }
    }
    let _ = write!(
        text,
        "\nWhen you are finished, run: \"$ORCXIDE_CLI\" orchestration report {id} --done \"what you did\" \
         (or --failed \"why\").\nWhen you need a decision, run: \"$ORCXIDE_CLI\" orchestration ask {id} \
         \"your question\" and wait for what it prints.\n"
    );
    text
}

/// The workers that the bot in `folder` started: the title of each, how far it is and its terminal.
pub fn workers_of(store: &Store, folder: &str) -> Vec<(String, &'static str, Option<u64>)> {
    let tasks: Tasks = store.read(FILE).unwrap_or_default();
    let of_bot = tasks.tasks.into_iter().rev();
    of_bot
        .filter(|task| task.bot.as_deref() == Some(folder))
        .map(|task| (task.title, task.status.name(), task.terminal))
        .collect()
}

pub fn run(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    act(&store()?, Context::of_user, here, words, as_json, out)
}

fn dispatch(
    store: &Store,
    context: &Context,
    here: &Path,
    id: u64,
    options: &[&str],
    out: &mut impl Write,
) -> Result<(), String> {
    let (agent, directory) = match options {
        [] => ("claude", here.to_path_buf()),
        ["--agent", agent] => (*agent, here.to_path_buf()),
        ["--cwd", directory] => ("claude", here.join(directory)),
        ["--agent", agent, "--cwd", directory] => (*agent, here.join(directory)),
        _ => return Err(usage()),
    };
    // Taken before the agent starts, so that two coordinators cannot both hand it out.
    let text = change(store, |tasks| {
        let task = tasks.get(id)?.clone();
        if task.status == Status::Dispatched || task.status == Status::Done {
            return Err(format!("task {id} is {}", task.status.name()));
        }
        if let Some(question) = task.open_question() {
            return Err(format!("task {id} waits for an answer to: {question}"));
        }
        let mut before = Vec::new();
        for &first in &task.after {
            let first = tasks.get(first)?.clone();
            if first.status != Status::Done {
                return Err(format!("task {} has to be done first", first.id));
            }
            before.push(first);
        }
        let claimed = tasks.get(id)?;
        claimed.status = Status::Dispatched;
        claimed.bot = std::env::var(crate::launch::BOT_VARIABLE).ok();
        Ok(brief(&task, &before))
    })?;
    let mut started = Vec::new();
    let words = [agent, "--", text.as_str()];
    let result =
        agent::start_in(context, &directory, &words, |_| Ok(()), &mut started).and_then(|()| {
            String::from_utf8_lossy(&started)
                .trim()
                .parse::<u64>()
                .map_err(|_| "the terminal has no number".to_owned())
        });
    change(store, |tasks| {
        let task = tasks.get(id)?;
        match &result {
            Ok(terminal) => task.terminal = Some(*terminal),
            Err(_) => task.status = Status::Pending,
        }
        Ok(())
    })?;
    writeln!(out, "{}", result?).map_err(|error| error.to_string())
}

/// Wait until one of the tasks has ended or asks something.
fn wait(
    store: &Store,
    ids: &[u64],
    limit: Option<Instant>,
    out: &mut impl Write,
) -> Result<(), String> {
    loop {
        for &id in ids {
            let task = task(store, id)?;
            let said = match (task.status, task.open_question()) {
                (Status::Done | Status::Failed, _) => Some(format!(
                    "{id}\t{}\t{}",
                    task.status.name(),
                    task.result.as_deref().unwrap_or_default()
                )),
                (_, Some(question)) => Some(format!("{id}\tasks\t{question}")),
                _ => None,
            };
            if let Some(said) = said {
                return writeln!(out, "{said}").map_err(|error| error.to_string());
            }
        }
        if limit.is_some_and(|limit| Instant::now() > limit) {
            return Err("timed out".to_owned());
        }
        thread::sleep(Duration::from_millis(200));
    }
}

/// Ask for a decision, and print it when it is made.
fn ask(
    store: &Store,
    id: u64,
    text: &str,
    limit: Instant,
    out: &mut impl Write,
) -> Result<(), String> {
    let index = change(store, |tasks| {
        let questions = &mut tasks.get(id)?.questions;
        questions.push(Question {
            text: text.to_owned(),
            answer: None,
        });
        Ok(questions.len() - 1)
    })?;
    loop {
        let answer = task(store, id)?
            .questions
            .get(index)
            .and_then(|q| q.answer.clone());
        if let Some(answer) = answer {
            return writeln!(out, "{answer}").map_err(|error| error.to_string());
        }
        if Instant::now() > limit {
            return Err("timed out: the question stays open".to_owned());
        }
        thread::sleep(Duration::from_millis(200));
    }
}

/// `--timeout SECONDS` at the end, or `default` seconds.
fn limit(options: &[&str], default: Option<u64>) -> Result<Option<Instant>, String> {
    let seconds = match options {
        [] => default,
        ["--timeout", seconds] => Some(seconds.parse().map_err(|_| usage())?),
        _ => return Err(usage()),
    };
    Ok(seconds.map(|s| Instant::now() + Duration::from_secs(s)))
}

fn create(store: &Store, title: &str, options: &[&str]) -> Result<u64, String> {
    let (pairs, rest) = options.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(usage());
    }
    let mut spec = String::new();
    let mut after = Vec::new();
    for [option, value] in pairs {
        match *option {
            "--spec" => (*value).clone_into(&mut spec),
            "--after" => after = value.split(',').map(number).collect::<Result<_, _>>()?,
            _ => return Err(usage()),
        }
    }
    change(store, |tasks| {
        for &first in &after {
            tasks.get(first)?;
        }
        tasks.last += 1;
        tasks.tasks.push(Task {
            id: tasks.last,
            title: title.to_owned(),
            spec,
            after,
            ..Task::default()
        });
        Ok(tasks.last)
    })
}

fn act(
    store: &Store,
    context: impl FnOnce() -> Result<Context, String>,
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        ["create", title, ref options @ ..] => {
            let id = create(store, title, options)?;
            writeln!(out, "{id}").map_err(|error| error.to_string())
        }
        ["list"] => {
            let tasks: Tasks = store.read(FILE)?;
            if as_json {
                return writeln!(out, "{}", json!(tasks.tasks)).map_err(|error| error.to_string());
            }
            tasks
                .tasks
                .iter()
                .try_for_each(|t| {
                    let asks = if t.open_question().is_some() {
                        " (asks)"
                    } else {
                        ""
                    };
                    writeln!(out, "{}\t{}{asks}\t{}", t.id, t.status.name(), t.title)
                })
                .map_err(|error| error.to_string())
        }
        ["show", id] => {
            let task = task(store, number(id)?)?;
            writeln!(out, "{}", json!(task)).map_err(|error| error.to_string())
        }
        ["dispatch", id, ref options @ ..] => {
            let id = number(id)?;
            dispatch(store, &context()?, here, id, options, out)
        }
        ["report", id, how @ ("--done" | "--failed"), result] => {
            let id = number(id)?;
            change(store, |tasks| {
                let task = tasks.get(id)?;
                task.status = if how == "--done" {
                    Status::Done
                } else {
                    Status::Failed
                };
                task.result = Some(result.to_owned());
                Ok(())
            })
        }
        // Give up on a worker that said nothing, to hand the task out again.
        ["reset", id] => {
            let id = number(id)?;
            change(store, |tasks| {
                let task = tasks.get(id)?;
                task.status = Status::Pending;
                task.terminal = None;
                task.result = None;
                Ok(())
            })
        }
        ["wait", ref rest @ ..] => {
            let split = rest
                .iter()
                .position(|w| *w == "--timeout")
                .unwrap_or(rest.len());
            let (ids, options) = rest.split_at(split);
            let ids: Vec<u64> = ids.iter().map(|w| number(w)).collect::<Result<_, _>>()?;
            if ids.is_empty() {
                return Err(usage());
            }
            wait(store, &ids, limit(options, None)?, out)
        }
        ["ask", id, text, ref options @ ..] => {
            let limit = limit(options, Some(600))?.ok_or_else(usage)?;
            ask(store, number(id)?, text, limit, out)
        }
        ["answer", id, text] => {
            let id = number(id)?;
            change(store, |tasks| {
                let open = tasks
                    .get(id)?
                    .questions
                    .iter_mut()
                    .find(|q| q.answer.is_none());
                open.ok_or("this task asks nothing")?.answer = Some(text.to_owned());
                Ok(())
            })
        }
        _ => Err(usage()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_wait_for_each_other_and_for_answers() {
        let root = std::env::temp_dir().join(format!("orcxide-orch-{}", std::process::id()));
        let store = Store::new(root.clone());
        let ask_it = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|&w| w.to_owned()).collect();
            let mut out = Vec::new();
            let none = || Err("no daemon here".to_owned());
            act(&store, none, Path::new("/"), &words, false, &mut out)
                .map(|()| String::from_utf8(out).expect("text"))
        };
        assert_eq!(
            ask_it(&["create", "parse", "--spec", "do it"]).expect("one"),
            "1\n"
        );
        assert_eq!(
            ask_it(&["create", "use", "--after", "1"]).expect("two"),
            "2\n"
        );
        assert!(ask_it(&["create", "x", "--after", "9"]).is_err());
        assert!(ask_it(&["wait", "1", "2", "--timeout", "0"]).is_err());
        assert!(ask_it(&["ask", "1", "which way?", "--timeout", "0"]).is_err());
        assert_eq!(
            ask_it(&["wait", "1"]).expect("asks"),
            "1\tasks\twhich way?\n"
        );
        ask_it(&["answer", "1", "left"]).expect("answer");
        assert!(ask_it(&["answer", "1", "right"]).is_err());
        ask_it(&["report", "1", "--done", "parsed"]).expect("report");
        assert_eq!(
            ask_it(&["wait", "2", "1"]).expect("done"),
            "1\tdone\tparsed\n"
        );

        let one = task(&store, 1).expect("one");
        let two = task(&store, 2).expect("two");
        let told = brief(&two, std::slice::from_ref(&one));
        assert!(told.contains("Result of task 1 (parse): parsed"));
        assert!(told.contains("orchestration report 2"));
        assert!(brief(&one, &[]).contains("Decided: which way? -> left"));
        assert_eq!(
            ask_it(&["list"]).expect("list"),
            "1\tdone\tparse\n2\tpending\tuse\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
