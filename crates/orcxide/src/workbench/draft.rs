//! Drafts of commit messages and pull requests, written by an agent that is asked once, without a terminal.

use crate::i18n::{tr, trf};
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::*;
use orcxide_core::source_ai::{
    ActionId, CUSTOM, DEFAULT_TEMPLATE, GENERATORS, Planned, Recipe, commit_message, commit_prompt,
    headless, plan_custom, pull_request_details, pull_request_prompt, render, since, staged, words,
};
use orcxide_core::{Error, branch_change, comparison_base, staged_change};

use super::Workbench;
use super::write::Form;
use crate::config::Recipes;

const COMMIT: &str = "Write a git commit message for the change below. A subject line of at most 72 characters, \
then, when it helps, an empty line and a short body. Answer with the message only.";
const PULL_REQUEST: &str = "Write a pull request title and description for the commits and the change below. The \
title on the first line, then an empty line, then the description in Markdown. Say only what the change shows. \
Answer with that only.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Draft {
    Commit,
    PullRequest,
}

/// The request for a draft of the program of `drafts.command`: the recipe, then the change.
fn request(directory: &Path, draft: Draft, recipes: &[Option<&Recipes>]) -> Result<String, Error> {
    let (recipe, change) = match draft {
        Draft::Commit => (COMMIT, staged_change(directory)?),
        Draft::PullRequest => {
            let base = comparison_base(directory)?;
            (PULL_REQUEST, branch_change(directory, &base)?)
        }
    };
    let chosen = instruction(draft, recipes);
    Ok(format!("{}\n\n{change}", chosen.unwrap_or(recipe)))
}

/// What `drafts.recipes` of the settings asks in the place of the usual words.
fn instruction<'a>(draft: Draft, recipes: &[Option<&'a Recipes>]) -> Option<&'a str> {
    recipes.iter().flatten().find_map(|r| match draft {
        Draft::Commit => r.commit.as_deref(),
        Draft::PullRequest => r.pull_request.as_deref(),
    })
}

/// Who is asked for a text, and how.
#[derive(Clone)]
pub(super) struct Writer {
    by: By,
    recipe: Recipe,
}

#[derive(Clone)]
enum By {
    /// The program of `drafts.command`, which reads the request and answers in plain words.
    Program(Vec<String>),
    /// An agent that is asked once, by its id.
    Agent(String),
    /// The custom command of Source Control AI.
    Custom(String),
    /// `agy`, asked over its protocol on a home of its own, found on the search path.
    Agy(Box<crate::acp::naming::Task>, OsString),
}

/// Run what was planned and give back what it wrote.
/// A raised `stop` kills the program that was asked.
fn run(planned: &Planned, directory: &Path, stop: Option<&AtomicBool>) -> Result<String, String> {
    let program = &planned.program;
    let failed = |error: std::io::Error| format!("{program}: {error}");
    let mut child = Command::new(program)
        .args(&planned.arguments)
        .envs(planned.environment.iter().map(|(n, v)| (n, v)))
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let stdin = child.stdin.take();
    let input = planned.input.as_deref().unwrap_or_default();
    // Written while the answer is read, so that neither side waits for the other.
    let done = std::thread::scope(|scope| {
        scope.spawn(move || {
            // A program may answer without reading all of it.
            stdin.map(|mut stdin| stdin.write_all(input.as_bytes()))
        });
        if let Some(stop) = stop {
            // The pipes are read by `wait_with_output`, so the program is only watched here.
            let id = child.id();
            let ended = std::sync::Arc::new(AtomicBool::new(false));
            let over = ended.clone();
            scope.spawn(move || {
                while !over.load(Ordering::Relaxed) {
                    if stop.load(Ordering::Relaxed) {
                        let _ = Command::new("kill").arg(id.to_string()).status();
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            });
            let done = child.wait_with_output();
            ended.store(true, Ordering::Relaxed);
            done
        } else {
            child.wait_with_output()
        }
    })
    .map_err(failed)?;
    let answer = String::from_utf8_lossy(&done.stdout).trim().to_owned();
    if !done.status.success() || answer.is_empty() {
        let said = String::from_utf8_lossy(&done.stderr);
        return Err(trf("{} gave no draft: {}", &[program, said.trim()]));
    }
    Ok(answer)
}

impl Writer {
    /// Who is asked, as it is written for people.
    pub(super) fn for_people(&self) -> String {
        match &self.by {
            By::Agent(agent) => GENERATORS
                .iter()
                .find(|(id, _)| id == agent)
                .map_or_else(|| agent.clone(), |(_, name)| (*name).to_owned()),
            By::Program(command) => command.first().cloned().unwrap_or_default(),
            By::Custom(_) => tr("Custom command").to_owned(),
            By::Agy(..) => "Antigravity".to_owned(),
        }
    }

    /// `agent` asked as `recipe` says; the program of `drafts.command` in its place where one is set.
    pub(super) fn of_agent(command: &[String], agent: &str, recipe: Recipe) -> Self {
        let by = if command.is_empty() {
            By::Agent(agent.to_owned())
        } else {
            By::Program(command.to_vec())
        };
        Self { by, recipe }
    }

    /// Who is asked: an agent's id, [`CUSTOM`], or the program of `drafts.command`.
    pub(super) fn name(&self) -> String {
        match &self.by {
            By::Program(command) => command.first().cloned().unwrap_or_default(),
            By::Agent(agent) => agent.clone(),
            By::Custom(_) => CUSTOM.to_owned(),
            By::Agy(..) => "antigravity".to_owned(),
        }
    }

    /// Have `agent` write, in place of the one that was chosen.
    pub(super) fn by_agent(&mut self, agent: String) {
        self.by = By::Agent(agent);
    }

    /// Have Antigravity write.
    pub(super) fn by_agy(&mut self, task: crate::acp::naming::Task, search: OsString) {
        self.by = By::Agy(Box::new(task), search);
    }

    /// What is answered in `directory` when `prompt` is asked.
    pub(super) fn ask(&self, directory: &Path, prompt: &str) -> Result<String, String> {
        self.ask_unless(directory, prompt, None)
    }

    /// As `ask`; a raised `stop` kills whoever is asked.
    pub(super) fn ask_unless(
        &self,
        directory: &Path,
        prompt: &str,
        stop: Option<&AtomicBool>,
    ) -> Result<String, String> {
        let said = |problem: &'static str| tr(problem).to_owned();
        let added = words(self.recipe.arguments.as_deref().unwrap_or_default()).map_err(said)?;
        let planned = match &self.by {
            // Where it is not to be asked, there is nothing to name the chat by.
            By::Agy(task, search) => {
                return task.ask(search, prompt).map(Option::unwrap_or_default);
            }
            By::Program(command) => {
                let (program, arguments) = command
                    .split_first()
                    .ok_or_else(|| said("Custom command is empty."))?;
                Planned {
                    program: program.clone(),
                    arguments: arguments.to_vec(),
                    environment: Vec::new(),
                    input: Some(prompt.to_owned()),
                }
            }
            By::Custom(line) if line.trim().is_empty() => {
                return Err(tr(
                    "Custom command is empty. Add one in Settings -> Git -> Source Control AI.",
                )
                .to_owned());
            }
            By::Custom(line) => {
                let mut planned = plan_custom(line, prompt).map_err(said)?;
                planned.arguments.extend(added);
                planned
            }
            By::Agent(agent) => {
                let model = self.recipe.model.as_deref();
                let effort = self.recipe.effort.as_deref();
                headless(agent, model, effort, &added, prompt).ok_or_else(|| {
                    let names = GENERATORS.map(|(_, name)| name).join(", ");
                    trf(
                        "Choose a supported Source Control AI agent for this action in Settings -> Git -> Source Control AI. Supported agents: {}, or Custom command.",
                        &[&names],
                    )
                })?
            }
        };
        run(&planned, directory, stop)
    }
}

/// What the writer gives for `draft` of what is in `directory`: a commit message, or the title of a pull request,
/// an empty line and its description.
fn drafted(
    writer: &Writer,
    directory: &Path,
    draft: Draft,
    recipes: &[Option<&Recipes>],
    title: &str,
) -> Result<String, String> {
    let said = |error: Error| error.to_string();
    if matches!(writer.by, By::Program(_)) {
        let request = request(directory, draft, recipes).map_err(said)?;
        return writer.ask(directory, &request);
    }
    // The template of the recipe, else what `drafts.recipes` adds to the usual words.
    let template = writer.recipe.template.clone().unwrap_or_else(|| {
        instruction(draft, recipes).map_or_else(
            || DEFAULT_TEMPLATE.to_owned(),
            |words| format!("{DEFAULT_TEMPLATE}\n\n{words}"),
        )
    });
    let filled = |variables: &[(&str, &str)], empty: &'static str| {
        let prompt = render(&template, variables);
        if prompt.trim().is_empty() {
            return Err(tr(empty).to_owned());
        }
        writer.ask(directory, &prompt)
    };
    match draft {
        Draft::Commit => {
            let staged = staged(directory).map_err(said)?;
            let base = commit_prompt(&staged);
            let answer = filled(
                &[
                    ("basePrompt", &base),
                    ("branch", staged.branch.as_deref().unwrap_or("(detached)")),
                    ("stagedFiles", &staged.summary),
                    ("stagedPatch", &staged.patch),
                    ("linkedIssue", ""),
                ],
                "Command template is empty for commit messages.",
            )?;
            Ok(commit_message(&answer))
        }
        Draft::PullRequest => {
            let from = comparison_base(directory).map_err(said)?;
            let since = since(directory, &from).map_err(said)?;
            let base = pull_request_prompt(&since, title, "");
            let answer = filled(
                &[
                    ("basePrompt", &base),
                    ("branch", since.branch.as_deref().unwrap_or("(detached)")),
                    ("baseBranch", &since.base),
                    ("currentTitle", title),
                    ("currentBody", ""),
                    ("commitSummary", &since.commits),
                    ("changedFiles", &since.files),
                    ("patch", &since.patch),
                    ("linkedIssue", ""),
                ],
                "Command template is empty for pull request details.",
            )?;
            let (title, body) = pull_request_details(&answer, title, "")
                .ok_or_else(|| tr("Generated pull request details could not be parsed."))?;
            Ok(format!("{title}\n\n{body}"))
        }
    }
}

impl Workbench {
    /// Who writes the text of `action` in `repository`: the agent of its recipe, else the program of
    /// `drafts.command`, else the preferred agent, else Claude.
    pub(super) fn writer(&self, action: ActionId, repository: Option<&Path>) -> Writer {
        let recipe = self.ai.config.recipe(action, repository);
        let preferred = Some(self.agents.default.clone()).filter(|a| !a.is_empty());
        let by = match recipe.named_agent() {
            Some(CUSTOM) => By::Custom(self.ai.config.command_in(repository).to_owned()),
            Some(agent) => By::Agent(agent.to_owned()),
            None if !self.ai.drafts.command.is_empty() => {
                By::Program(self.ai.drafts.command.clone())
            }
            None => By::Agent(preferred.unwrap_or_else(|| "claude".to_owned())),
        };
        Writer { by, recipe }
    }

    pub(super) fn draft(&mut self, draft: Draft, window: &Window, cx: &mut Context<Self>) {
        let directory = self.diff.directory.clone();
        self.diff.problem = Some(tr("Drafting…").into());
        cx.notify();
        let drafting = self.ask_draft(directory.clone(), draft, String::new(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let drafted = drafting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.diff.directory != directory {
                    return;
                }
                match drafted {
                    Ok(text) => {
                        this.diff.problem = None;
                        match draft {
                            Draft::Commit => this.set_message(&text, window, cx),
                            Draft::PullRequest => this.show_draft(&text, window, cx),
                        }
                    }
                    Err(problem) => this.diff.problem = Some(problem.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Have the title and the description of a new pull request written, when it has no description. What is typed
    /// in the meantime stays.
    pub(super) fn draft_details(
        &mut self,
        form: &Form,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = self.line_field(form.title_field(), window, cx);
        let body = self.text_field(form.body_field(), window, cx);
        if !body.read(cx).value().is_empty() {
            return;
        }
        let was = title.read(cx).value().to_string();
        let directory = form.directory.clone();
        let form = form.clone();
        let asked = self.ask_draft(directory, Draft::PullRequest, was.clone(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let drafted = asked.await;
            let _ = this.update_in(cx, |this, window, cx| match drafted {
                Ok(text) => this.take_draft(&form, &text, (&was, ""), window, cx),
                Err(problem) => this.tell(problem, cx),
            });
        })
        .detach();
    }

    /// Put a drafted title and description into the fields of `form`, each unless it was changed from `was` since.
    pub(super) fn take_draft(
        &mut self,
        form: &Form,
        text: &str,
        was: (&str, &str),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (heading, rest) = text.split_once('\n').unwrap_or((text, ""));
        let heading = heading.trim_start_matches('#').trim().to_owned();
        let title = self.line_field(form.title_field(), window, cx);
        if title.read(cx).value() == was.0 {
            title.update(cx, |input, cx| input.set_value(heading, window, cx));
        }
        let body = self.text_field(form.body_field(), window, cx);
        if body.read(cx).value() == was.1 {
            let rest = rest.trim().to_owned();
            body.update(cx, |input, cx| input.set_value(rest, window, cx));
        }
    }

    /// Ask for a draft of what is in `directory`; `title` is that of a pull request that is being written.
    pub(super) fn ask_draft(
        &self,
        directory: PathBuf,
        draft: Draft,
        title: String,
        cx: &Context<Self>,
    ) -> Task<Result<String, String>> {
        let repository: Option<PathBuf> = self.sidebar.repository_holding(&directory);
        let action = match draft {
            Draft::Commit => ActionId::CommitMessage,
            Draft::PullRequest => ActionId::PullRequest,
        };
        let writer = self.writer(action, repository.as_deref());
        let config = self.ai.drafts.clone();
        cx.background_spawn(async move {
            let own = repository.and_then(|r| config.repositories.get(&r));
            let recipes = [own, Some(&config.recipes)];
            let mut answer = drafted(&writer, &directory, draft, &recipes, &title)?;
            if !config.attribution.is_empty() {
                answer = format!("{answer}\n\n{}", config.attribution);
            }
            Ok(answer)
        })
    }

    /// A pull request is longer than a field: it is edited as a file.
    fn show_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self
            .status_directory
            .clone()
            .unwrap_or_else(std::env::temp_dir);
        let file = directory.join(format!("pull-request-{}.md", std::process::id()));
        let written =
            std::fs::create_dir_all(&directory).and_then(|()| std::fs::write(&file, text));
        match written {
            Ok(()) => self.view_file(&file, window, cx),
            Err(error) => self.diff.problem = Some(error.to_string().into()),
        }
    }

    pub(super) fn draft_button(draft: Draft, name: &'static str, cx: &Context<Self>) -> AnyElement {
        div()
            .id(name)
            .px_2()
            .border_1()
            .rounded_md()
            .child(name)
            .on_click(cx.listener(move |this, _, window, cx| this.draft(draft, window, cx)))
            .into_any_element()
    }
}
