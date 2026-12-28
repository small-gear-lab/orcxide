// Ported from Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/shared/source-control/ai/generation/commit-message-prompt.ts
//   src/shared/source-control/ai/generation/commit-message-generation.ts
//   src/shared/source-control/ai/generation/pull-request-generation.ts
//   src/shared/source-control/ai/generation/commit-message-agent-output.ts
//   src/shared/source-control/ai/generation/commit-message-agent-specs-primary.ts
//   src/shared/source-control/ai/generation/commit-message-agent-specs-secondary.ts
//   src/shared/text-generation/launch/claude-background-run-isolation.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A commit message or the details of a pull request, asked of an agent once and without a terminal.

use std::path::Path;

use serde_json::Value;

use super::Planned;
use crate::{Error, git};

const DIFF_BUDGET: usize = 200_000;

/// The agents that can be asked once, by id and by name.
pub const GENERATORS: [(&str, &str); 6] = [
    ("claude", "Claude"),
    ("codex", "Codex"),
    ("pi", "Pi"),
    ("cursor", "Cursor"),
    ("amp", "Amp"),
    ("copilot", "GitHub Copilot"),
];

/// What is staged, as the prompt of a commit message says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    /// None when no branch is checked out.
    pub branch: Option<String>,
    /// `git diff --cached --name-status`.
    pub summary: String,
    pub patch: String,
}

/// What a branch has since it left its base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Since {
    pub branch: Option<String>,
    pub base: String,
    pub commits: String,
    pub files: String,
    pub patch: String,
}

fn branch(directory: &Path) -> Option<String> {
    git::run_lossy(directory, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

const PLAIN: [&str; 3] = ["--no-color", "--no-ext-diff", "--no-textconv"];

fn diff(directory: &Path, of: &[&str]) -> Result<String, Error> {
    let arguments = [&["diff"][..], &PLAIN, of].concat();
    git::run_lossy(directory, &arguments)
}

/// # Errors
///
/// When `git` fails, or nothing is staged.
pub fn staged(directory: &Path) -> Result<Staged, Error> {
    let summary = diff(directory, &["--cached", "--name-status"])?
        .trim()
        .to_owned();
    if summary.is_empty() {
        return Err(Error::Invalid(crate::words::said(
            "No staged changes to summarize.",
            &[],
        )));
    }
    Ok(Staged {
        branch: branch(directory),
        patch: diff(directory, &["--cached"])?,
        summary,
    })
}

/// # Errors
///
/// When `git` fails, or the branch has nothing of its own.
pub fn since(directory: &Path, base: &str) -> Result<Since, Error> {
    if base.starts_with('-') {
        return Err(Error::Invalid(crate::words::said(
            "{} is not a branch name",
            &[&format!("{base:?}")],
        )));
    }
    let range = format!("{base}..HEAD");
    let commits = git::run_lossy(directory, &["log", "--format=%s", &range, "--"])?
        .trim()
        .to_owned();
    let from = format!("{base}...HEAD");
    let files = diff(directory, &["--name-status", &from, "--"])?
        .trim()
        .to_owned();
    if commits.is_empty() && files.is_empty() {
        return Err(Error::Invalid(crate::words::said(
            "No branch changes to summarize.",
            &[],
        )));
    }
    Ok(Since {
        branch: branch(directory),
        base: base.to_owned(),
        patch: diff(directory, &[&from, "--"])?,
        commits,
        files,
    })
}

/// The start of `value`, at most `bytes` long, cut between characters.
fn start(value: &str, bytes: usize) -> &str {
    let mut end = bytes.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

fn limited(value: &str, most: usize) -> String {
    if value.len() <= most {
        return value.to_owned();
    }
    let kept = start(value, most);
    let omitted = value.len() - kept.len();
    format!("{kept}\n\n[truncated: {omitted} characters omitted]")
}

/// `section` in `limit`, ending at a line unless that would lose most of it.
fn clipped(section: &str, limit: usize) -> String {
    if section.len() <= limit {
        return section.to_owned();
    }
    let marker = |omitted: usize| format!("\n...(diff truncated, {omitted} bytes omitted)\n");
    let room = marker(section.len());
    if room.len() >= limit {
        return start(&room, limit).to_owned();
    }
    let target = limit - room.len();
    let kept = start(section, target);
    let kept = match kept.rfind('\n') {
        Some(at) if at > target / 2 => &kept[..at],
        _ => kept,
    };
    format!("{kept}{}", marker(section.len() - kept.len()))
}

/// The diff in `budget`, shared among its files so that a large one does not crowd out the others.
fn truncated(diff: &str, budget: usize) -> String {
    if diff.len() <= budget {
        return diff.to_owned();
    }
    let mut sections = Vec::new();
    let mut from = 0;
    for (at, _) in diff.match_indices("\ndiff --git ") {
        sections.push(&diff[from..=at]);
        from = at + 1;
    }
    sections.push(&diff[from..]);
    let mut given = vec![0; sections.len()];
    let mut wanting: Vec<usize> = (0..sections.len()).collect();
    let mut left = budget;
    while !wanting.is_empty() {
        let share = left / wanting.len();
        if share == 0 {
            break;
        }
        wanting.retain(|&i| {
            let need = sections[i].len() - given[i];
            let grant = need.min(share);
            given[i] += grant;
            left -= grant;
            grant < need
        });
    }
    sections
        .iter()
        .zip(given)
        .map(|(section, limit)| clipped(section, limit))
        .collect()
}

const fn or<'a>(value: &'a str, otherwise: &'a str) -> &'a str {
    if value.is_empty() { otherwise } else { value }
}

#[must_use]
pub fn commit_prompt(staged: &Staged) -> String {
    let patch = if staged.patch.trim().is_empty() {
        "(diff omitted — too large to read; infer the change from the staged file list above)"
            .to_owned()
    } else {
        truncated(&staged.patch, DIFF_BUDGET)
    };
    format!(
        "You are generating a single git commit message.
Return only the commit message text. Do not include a preamble, quotes, or code fences.

Rules:
- First line: imperative mood, <= 72 chars, no trailing period.
- Optional body: blank line, then short wrapped bullet points or prose explaining WHY.
- Capture the primary user-visible or developer-visible change.
- Use only the staged changes below as context.
- Do not include \"Co-authored-by\" or other git trailers.

Branch: {}

Staged files:
{}

Staged patch:
```diff
{patch}
```",
        staged.branch.as_deref().unwrap_or("(detached)"),
        limited(&staged.summary, 6_000),
    )
}

/// `title` and `body` are what the form has already.
#[must_use]
pub fn pull_request_prompt(since: &Since, title: &str, body: &str) -> String {
    format!(
        "You are generating pull request details.
Return ONLY compact JSON with this exact shape:
{{\"base\":\"branch-name\",\"title\":\"short title\",\"body\":\"markdown description\",\"draft\":false}}

Rules:
- Use the branch diff and commits below as source of truth.
- Keep the base branch as the current base unless the diff clearly targets a different branch.
- Title: concise, specific, no trailing period.
- Body: start with `## Problem`, then `## Solution`, in simple ELI5 language before details.
- Reuse equivalent existing sections instead of duplicating them.
- No hosted-review issue is linked; do not invent one.
- Retain every heading, required section, and checklist from Current description; add Problem and Solution first when absent.
- Include testing notes only when evidence exists.
- Leave genuinely unknown template items as TODO or unchecked instead of deleting them.
- draft: true only when the changes clearly look unfinished, WIP, or unsafe to review.
- Do not include labels, reviewers, code fences, prose, or any keys beyond base/title/body/draft.

Head branch: {}
Current base: {}
Current title: {}
Current description: {}
Current draft: false
Linked hosted-review issue: (none)

Commits:
{}

Changed files:
{}

Patch:
```diff
{}
```

Final output requirement:
Return compact JSON only with keys base, title, body, and draft. No prose or code fences.",
        since.branch.as_deref().unwrap_or("(detached)"),
        since.base,
        or(title, "(empty)"),
        or(body, "(empty)"),
        limited(or(&since.commits, "(none)"), 8_000),
        limited(or(&since.files, "(none)"), 8_000),
        truncated(&since.patch, DIFF_BUDGET),
    )
}

/// What an agent wrote, without its progress, reasoning, fence and list marker.
#[must_use]
pub fn cleaned(raw: &str) -> String {
    let mut text = raw.replace("\r\n", "\n").trim().to_owned();
    if let Some((first, rest)) = text.split_once('\n') {
        let word = first
            .split(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let dots = !first.trim().is_empty() && first.trim().chars().all(|c| c == '.' || c == '…');
        if word == "generating" || word == "thinking" || dots {
            text = rest.trim().to_owned();
        }
    }
    for (open, close) in [("<think>", "</think>"), ("◁think▷", "◁/think▷")] {
        if let Some(inside) = text.strip_prefix(open)
            && let Some((_, after)) = inside.split_once(close)
        {
            text = after.trim().to_owned();
        }
    }
    if let Some(fenced) = text.strip_prefix("```").and_then(|t| t.strip_suffix("```"))
        && let Some((_, inside)) = fenced.split_once('\n')
    {
        text = inside.trim().to_owned();
    }
    let numbered = text.trim_start_matches(|c: char| c.is_ascii_digit());
    let marked = text
        .strip_prefix(['-', '*', '•', '●'])
        .or_else(|| {
            (numbered.len() < text.len())
                .then(|| numbered.strip_prefix(['.', ')']))
                .flatten()
        })
        .filter(|rest| rest.starts_with(char::is_whitespace));
    marked.map_or_else(|| text.clone(), |rest| rest.trim().to_owned())
}

/// The commit message in what an agent wrote.
#[must_use]
pub fn commit_message(raw: &str) -> String {
    let text = cleaned(raw);
    let (subject, body) = text.split_once('\n').unwrap_or((&text, ""));
    let subject = subject.trim().trim_end_matches('.').trim_end();
    let subject = or(subject, "Update project files");
    match body.trim() {
        "" => subject.to_owned(),
        body => format!("{subject}\n\n{body}"),
    }
}

/// The title and the description in what an agent wrote; `title` and `body` stand for what it left out.
#[must_use]
pub fn pull_request_details(raw: &str, title: &str, body: &str) -> Option<(String, String)> {
    let text = raw.trim();
    let from = text.find('{')?;
    let to = text.rfind('}')?;
    let said: Value = serde_json::from_str(text.get(from..=to)?).ok()?;
    let said = said.as_object()?;
    let field = |name: &str| said.get(name).and_then(Value::as_str);
    let title = field("title")
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map_or_else(|| title.trim(), |t| t.trim_end_matches('.'));
    let body = field("body").map_or(body, str::trim_end);
    Some((
        or(title, "Update project files").to_owned(),
        body.to_owned(),
    ))
}

/// How `agent` is asked once, with the model and the effort of the recipe or its usual ones.
///
/// `added` are the arguments of the recipe; a model among them takes the place of ours. None for an agent that
/// cannot be asked so.
#[must_use]
pub fn headless(
    agent: &str,
    model: Option<&str>,
    effort: Option<&str>,
    added: &[String],
    prompt: &str,
) -> Option<Planned> {
    let (program, fallback, low) = match agent {
        "claude" => ("claude", "sonnet", true),
        "codex" => ("codex", "gpt-5.6-terra", true),
        "pi" => ("pi", "", false),
        "cursor" => ("cursor-agent", "auto", false),
        "amp" => ("amp", "smart", false),
        "copilot" => ("copilot", "auto", false),
        _ => return None,
    };
    let model = model.filter(|m| !m.is_empty() && *m != "default");
    // The usual effort is of the usual model only.
    let effort = effort.or_else(|| (low && model.is_none()).then_some("low"));
    let flag = if agent == "amp" { "--mode" } else { "--model" };
    let named = added
        .iter()
        .any(|a| a == flag || a.split_once('=').is_some_and(|(name, _)| name == flag));
    let model = Some(model.unwrap_or(fallback)).filter(|m| !named && !m.is_empty());
    let own_settings = added.iter().any(|a| a.starts_with("--settings"));
    let (mut arguments, input) = words_of(agent, model, effort, own_settings, prompt);
    arguments.extend(added.iter().cloned());
    Some(Planned {
        program: program.to_owned(),
        arguments,
        environment: Vec::new(),
        input,
    })
}

/// The arguments of `agent`, and what it is given to read.
fn words_of(
    agent: &str,
    model: Option<&str>,
    effort: Option<&str>,
    own_settings: bool,
    prompt: &str,
) -> (Vec<String>, Option<String>) {
    let flag = if agent == "amp" { "--mode" } else { "--model" };
    let mut arguments: Vec<String> = Vec::new();
    let mut put = |words: &[&str]| arguments.extend(words.iter().map(|w| (*w).to_owned()));
    let mut input = Some(prompt.to_owned());
    let (first, effort_flag): (&[&str], Option<&str>) = match agent {
        "claude" => (
            &["-p", "--no-session-persistence", "--output-format", "text"],
            Some("--effort"),
        ),
        "codex" => (
            &[
                "exec",
                "--ephemeral",
                "--skip-git-repo-check",
                "-s",
                "read-only",
            ],
            None,
        ),
        "pi" => (
            &[
                "--print",
                "--no-session",
                "--no-tools",
                "--no-skills",
                "--no-context-files",
                "--mode",
                "text",
            ],
            Some("--thinking"),
        ),
        "cursor" => (
            &[
                "--print",
                "--mode",
                "ask",
                "--trust",
                "--output-format",
                "text",
            ],
            None,
        ),
        "amp" => (
            &[
                "--execute",
                "--no-notifications",
                "--no-ide",
                "--no-jetbrains",
            ],
            Some("--effort"),
        ),
        _ => {
            input = None;
            (
                &["--silent", "--stream", "off", "--no-custom-instructions"],
                Some("--effort"),
            )
        }
    };
    if input.is_none() {
        put(&["--prompt", prompt]);
    }
    put(first);
    if let Some(model) = model {
        put(&[flag, model]);
    }
    if let Some(effort) = effort {
        if let Some(effort_flag) = effort_flag {
            put(&[effort_flag, effort]);
        } else if agent == "codex" {
            put(&["-c", &format!("model_reasoning_effort={effort}")]);
        }
    }
    if agent == "claude" {
        let tools = "Read,Grep,Glob";
        put(&["--tools", tools, "--allowedTools", tools]);
        put(&["--permission-mode", "dontAsk", "--strict-mcp-config"]);
        if !own_settings {
            put(&["--settings", r#"{"disableAllHooks":true}"#]);
        }
    }
    if agent == "copilot" {
        put(&["--available-tools=view,glob,grep", "--allow-tool=read"]);
        put(&[
            "--deny-tool=write",
            "--deny-tool=shell",
            "--deny-tool=memory",
        ]);
        put(&["--disable-builtin-mcps", "--allow-all-paths"]);
    }
    (arguments, input)
}

#[cfg(test)]
mod tests {
    use super::{commit_message, headless, pull_request_details, truncated};

    #[test]
    fn a_large_diff_is_shared_among_its_files() {
        let large = format!("diff --git a/big b/big\n{}", "+x\n".repeat(400));
        let diff = format!("{large}diff --git a/small b/small\n+kept\n");
        let cut = truncated(&diff, 300);
        assert!(cut.contains("+kept"), "{cut}");
        assert!(cut.contains("diff truncated"), "{cut}");
        assert!(cut.len() <= 300, "{}", cut.len());
    }

    #[test]
    fn what_an_agent_wrote_is_cleaned() {
        let said = "Generating...\n<think>no</think>\n```text\n- Add b.\n\nBecause.\n```";
        assert_eq!(commit_message(said), "Add b\n\nBecause.");
        assert_eq!(commit_message("."), "Update project files");
        let said = "Here: {\"title\":\"Say hi.\",\"body\":\"All of it.\\n\"}";
        let found = pull_request_details(said, "Old", "").unwrap();
        assert_eq!(found, ("Say hi".to_owned(), "All of it.".to_owned()));
        assert_eq!(pull_request_details("Say hi", "", ""), None);
    }

    #[test]
    fn an_agent_is_asked_with_its_usual_model_unless_one_is_named() {
        let usual = headless("claude", None, None, &[], "ask").unwrap();
        assert_eq!(usual.input.as_deref(), Some("ask"));
        let words = usual.arguments.join(" ");
        assert!(words.contains("--model sonnet --effort low"), "{words}");
        let added = ["--model".to_owned(), "x".to_owned()];
        let named = headless("codex", None, None, &added, "ask").unwrap();
        assert_eq!(
            named.arguments.iter().filter(|a| *a == "--model").count(),
            1
        );
        let asked = headless("copilot", None, None, &[], "ask").unwrap();
        assert_eq!((asked.input, asked.arguments[1].as_str()), (None, "ask"));
        assert!(headless("gemini", None, None, &[], "ask").is_none());
    }
}
