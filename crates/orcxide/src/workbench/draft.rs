//! Drafts of commit messages and pull requests, written by an agent that is asked once, without a terminal.

use crate::i18n::{tr, trf};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gpui_kit::*;
use orcxide_core::{Error, branch_change, comparison_base, find_command, staged_change};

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

/// The request for a draft: the recipe, then the change.
fn request(directory: &Path, draft: Draft, recipes: &[Option<&Recipes>]) -> Result<String, Error> {
    let chosen = recipes.iter().flatten().find_map(|r| match draft {
        Draft::Commit => r.commit.as_deref(),
        Draft::PullRequest => r.pull_request.as_deref(),
    });
    let (recipe, change) = match draft {
        Draft::Commit => (COMMIT, staged_change(directory)?),
        Draft::PullRequest => {
            let base = comparison_base(directory)?;
            (PULL_REQUEST, branch_change(directory, &base)?)
        }
    };
    Ok(format!("{}\n\n{change}", chosen.unwrap_or(recipe)))
}

/// Hand the request to the program and give back what it wrote.
pub(super) fn ask(command: &[String], directory: &Path, request: &str) -> Result<String, String> {
    let (program, arguments) = command
        .split_first()
        .ok_or_else(|| tr("neither claude nor codex is installed: set drafts.command"))?;
    let failed = |error: std::io::Error| format!("{program}: {error}");
    let mut child = Command::new(program)
        .args(arguments)
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let stdin = child.stdin.take();
    // Written while the answer is read, so that neither side waits for the other.
    let done = std::thread::scope(|scope| {
        scope.spawn(move || {
            // A program may answer without reading all of it.
            stdin.map(|mut stdin| stdin.write_all(request.as_bytes()))
        });
        child.wait_with_output()
    })
    .map_err(failed)?;
    let answer = String::from_utf8_lossy(&done.stdout).trim().to_owned();
    if !done.status.success() || answer.is_empty() {
        let said = String::from_utf8_lossy(&done.stderr);
        return Err(trf("{} gave no draft: {}", &[program, said.trim()]));
    }
    Ok(answer)
}

impl Workbench {
    /// The command of the settings, or else the first of Claude Code and Codex that is there.
    pub(super) fn draft_command(&self) -> Vec<String> {
        if !self.ai.drafts.command.is_empty() {
            return self.ai.drafts.command.clone();
        }
        let search = std::env::var_os("PATH").unwrap_or_default();
        // Both read the request from their input and end after answering.
        [["claude", "-p"], ["codex", "exec"]]
            .into_iter()
            .find(|[program, _]| find_command(program, &search).is_some())
            .map_or_default(|words| words.map(str::to_owned).into())
    }

    pub(super) fn draft(&mut self, draft: Draft, window: &Window, cx: &mut Context<Self>) {
        let directory = self.diff.directory.clone();
        self.diff.problem = Some(tr("Drafting…").into());
        cx.notify();
        let drafting = self.ask_draft(directory.clone(), draft, cx);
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
        let asked = self.ask_draft(form.directory.clone(), Draft::PullRequest, cx);
        cx.spawn_in(window, async move |this, cx| {
            let drafted = asked.await;
            let _ = this.update_in(cx, |this, window, cx| match drafted {
                Ok(text) => {
                    let (heading, rest) = text.split_once('\n').unwrap_or((&text, ""));
                    let heading = heading.trim_start_matches('#').trim().to_owned();
                    if title.read(cx).value() == was {
                        title.update(cx, |input, cx| input.set_value(heading, window, cx));
                    }
                    if body.read(cx).value().is_empty() {
                        let rest = rest.trim().to_owned();
                        body.update(cx, |input, cx| input.set_value(rest, window, cx));
                    }
                }
                Err(problem) => this.tell(problem, cx),
            });
        })
        .detach();
    }

    /// Ask the program of the settings for a draft of what is in `directory`.
    fn ask_draft(
        &self,
        directory: PathBuf,
        draft: Draft,
        cx: &Context<Self>,
    ) -> Task<Result<String, String>> {
        let command = self.draft_command();
        let config = self.ai.drafts.clone();
        let repository: Option<PathBuf> = self.sidebar.repository_holding(&directory);
        cx.background_spawn(async move {
            let own = repository.and_then(|r| config.repositories.get(&r));
            let request = request(&directory, draft, &[own, Some(&config.recipes)])
                .map_err(|error| error.to_string())?;
            let mut answer = ask(&command, &directory, &request)?;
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
