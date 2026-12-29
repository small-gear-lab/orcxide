// What a run can be told beside its prompt, the limits of these and what is said follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/shared/agent-launch/startup/automation-extra-agent-args.ts
//   src/shared/automations/launch/automation-extra-agent-args-record.ts
//   src/shared/automations/launch/automation-precheck.ts
//   src/main/automations/launch/automation-workspace-create.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! How the runs of an automation are started: in which workspace, with which model, and by which clock.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::model_arguments;
use serde::{Deserialize, Serialize};

use crate::bot_tools::words;
use crate::config::Surface;
use crate::i18n::{tr, trf};

/// How long a check before a run may take when nothing else is said, and at most, in seconds.
pub const PRECHECK_TIMEOUT: u32 = 60;
pub const PRECHECK_TIMEOUT_MAX: u32 = 600;
/// How long the extra arguments may be.
const ARGUMENTS: usize = 4096;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunOptions {
    /// Each run makes a worktree of its own, instead of working in the directory of the automation.
    pub new_workspace: bool,
    /// What such a worktree starts from; the base of the project when none.
    pub base_branch: Option<String>,
    /// Run the setup script of the project in it, when its commands were accepted.
    pub setup: bool,
    /// The agent that a bot's automation runs on instead of the bot's own.
    pub agent: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Extra arguments for the agent, as typed.
    pub arguments: Option<String>,
    /// The zone that the schedule is read in; that of this computer when none.
    pub timezone: Option<String>,
    /// How long the check before a run may take, in seconds.
    pub precheck_timeout: Option<u32>,
    /// What the workspace of a run shows its agent as; its terminal when none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<Surface>,
}

impl RunOptions {
    /// The zone that the schedule is read in.
    pub fn zone(&self) -> Result<TimeZone, String> {
        self.timezone.as_ref().map_or_else(
            || Ok(TimeZone::system()),
            |name| TimeZone::get(name).map_err(|_| trf("{} is not a time zone", &[name])),
        )
    }

    pub fn precheck_seconds(&self) -> u32 {
        self.precheck_timeout
            .unwrap_or(PRECHECK_TIMEOUT)
            .clamp(1, PRECHECK_TIMEOUT_MAX)
    }

    /// Whether the agent is told anything at its start, which a terminal that is used again cannot be.
    const fn launches(&self) -> bool {
        self.model.is_some() || self.effort.is_some() || self.arguments.is_some()
    }

    /// The arguments for the agent, `claude` or `codex`.
    pub fn launch_arguments(&self, agent: &str) -> Result<Vec<String>, String> {
        let mut found = Vec::new();
        if let Some(model) = &self.model {
            found.extend(model_arguments(agent, model));
        }
        if let Some(effort) = &self.effort {
            if !effort.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(trf("{} is not an effort level", &[effort]));
            }
            if agent == "codex" {
                found.extend(["-c".to_owned(), format!("model_reasoning_effort={effort}")]);
            } else {
                found.extend(["--effort".to_owned(), effort.clone()]);
            }
        }
        if let Some(extra) = &self.arguments {
            found.extend(extra_arguments(agent, extra)?);
        }
        Ok(found)
    }

    /// Why these cannot go together with what else the automation says.
    pub fn checked(&self, agent: &str, reuse: bool) -> Result<(), String> {
        let own = self
            .agent
            .as_deref()
            .and_then(|agent| agent.split(':').next());
        let agent = own.unwrap_or(agent);
        self.zone()?;
        self.launch_arguments(agent)?;
        if reuse && (self.new_workspace || self.launches()) {
            return Err(crate::i18n::tr(
                "Agent launch settings require a fresh session for every run.",
            )
            .to_owned());
        }
        // It is an argument of `git`: with a `-` in front it would be taken for an option.
        if self
            .base_branch
            .as_ref()
            .is_some_and(|b| b.starts_with('-'))
        {
            return Err(crate::i18n::tr("A branch does not start with a dash.").to_owned());
        }
        Ok(())
    }

    /// Take the option `option` of the command line; false when it is none of these.
    pub fn take(&mut self, option: &str, value: &str) -> Result<bool, String> {
        let given = || Some(value.to_owned()).filter(|value| !value.is_empty());
        match option {
            "--workspace-mode" => {
                self.new_workspace = match value {
                    "new_per_run" | "new-per-run" => true,
                    "existing" => false,
                    _ => {
                        return Err(crate::i18n::tr(
                            "--workspace-mode must be existing or new_per_run",
                        )
                        .to_owned());
                    }
                };
            }
            "--base-branch" => self.base_branch = given(),
            "--setup" => {
                self.setup = match value {
                    "run" => true,
                    "skip" => false,
                    _ => return Err(crate::i18n::tr("--setup must be run or skip").to_owned()),
                };
            }
            "--bot-agent" => {
                let agent = given().filter(|agent| agent != "bot");
                if let Some(agent) = &agent
                    && !matches!(agent.split(':').next(), Some("claude" | "codex"))
                {
                    return Err("automations run claude or codex".to_owned());
                }
                // Another agent starts on its own defaults.
                if agent != self.agent {
                    (self.model, self.effort) = (None, None);
                }
                self.agent = agent;
            }
            "--model" => self.model = given(),
            "--effort" => self.effort = given(),
            "--extra-agent-args" => self.arguments = given(),
            "--timezone" => self.timezone = given(),
            "--precheck-timeout" => {
                let seconds = value.parse().ok();
                let seconds = seconds.filter(|s| (1..=PRECHECK_TIMEOUT_MAX).contains(s));
                self.precheck_timeout =
                    Some(seconds.ok_or("--precheck-timeout takes 1 to 600 seconds")?);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// Why a choice of the setup is refused for an automation that makes no worktree, in the words of Orca.
pub const SETUP_WITHOUT_A_WORKTREE: &str = "--setup only applies to automations that create a new worktree per run, but this one runs in an existing worktree. Pass --workspace-mode new-per-run or omit --setup.";

/// What is wrong with an extra argument, in the words of Orca.
const TERMINATOR: &str = "\"--\" isn't allowed in extra arguments.";
const NOT_AN_OPTION: &str = "\"{}\" isn't an option. Extra arguments for {} accept only: {}.";
const NOT_ALLOWED: &str = "\"{}\" isn't allowed in extra arguments for {}. Allowed: {}.";
const MISSING_VALUE: &str = "\"{}\" needs a value.";
const VALUE_NOT_ALLOWED: &str =
    "\"{} {}\" isn't allowed. {} extra arguments accept only \"{} {}<level>\".";

/// The extra arguments of `agent`: only those that choose a model, an effort or one more directory, so that nothing of
/// the permissions, the prompt or the configuration can be changed by them.
fn extra_arguments(agent: &str, text: &str) -> Result<Vec<String>, String> {
    if text.len() > ARGUMENTS {
        return Err(crate::i18n::tr("Extra arguments must be 4 KB or less.").to_owned());
    }
    if text.chars().any(char::is_control) {
        return Err(crate::i18n::tr(
            "Extra arguments cannot contain control characters or line breaks.",
        )
        .to_owned());
    }
    let words = words(text).ok_or_else(|| trf("Extra arguments are invalid: {}", &[text]))?;
    let allowed: &[(&str, Option<&str>)] = if agent == "codex" {
        &[
            ("-m", None),
            ("--model", None),
            ("-c", Some("model_reasoning_effort=")),
            ("--config", Some("model_reasoning_effort=")),
        ]
    } else {
        &[("--model", None), ("--effort", None), ("--add-dir", None)]
    };
    let program = if agent == "codex" { "Codex" } else { "Claude" };
    let names: Vec<&str> = allowed.iter().map(|(name, _)| *name).collect();
    let names = names.join(", ");
    let mut rest = words.iter();
    while let Some(word) = rest.next() {
        if word == "--" {
            return Err(tr(TERMINATOR).to_owned());
        }
        if !word.starts_with('-') {
            return Err(trf(NOT_AN_OPTION, &[word, program, &names]));
        }
        let (option, joined) = match word.split_once('=') {
            Some((option, value)) if option.starts_with("--") => (option, Some(value)),
            _ => (word.as_str(), None),
        };
        let found = allowed.iter().find(|(name, _)| *name == option);
        let (_, prefix) = found.ok_or_else(|| trf(NOT_ALLOWED, &[option, program, &names]))?;
        let value = joined.or_else(|| rest.next().map(String::as_str));
        let value = value.filter(|value| !value.is_empty() && !value.starts_with('-'));
        let value = value.ok_or_else(|| trf(MISSING_VALUE, &[option]))?;
        if let Some(prefix) = prefix.filter(|prefix| !value.starts_with(prefix)) {
            return Err(trf(
                VALUE_NOT_ALLOWED,
                &[option, value, program, option, prefix],
            ));
        }
    }
    Ok(words)
}

/// The name of the worktree of one run: the automation and the time it was for.
pub fn workspace_name(automation: &str, at: i64) -> String {
    let mut slug = String::new();
    for character in automation.to_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(40).collect();
    let slug = if slug.is_empty() { "run" } else { &slug };
    let stamp = Timestamp::from_second(at).map_or_else(
        |_| at.to_string(),
        |at| {
            TimeZone::UTC
                .to_datetime(at)
                .strftime("%Y%m%dT%H%M")
                .to_string()
        },
    );
    format!("auto-{slug}-{stamp}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_agent_of_a_bot_starts_on_its_own_defaults() {
        let mut options = RunOptions::default();
        options.take("--model", "opus").expect("model");
        options.take("--bot-agent", "codex").expect("agent");
        assert_eq!(
            (options.agent.as_deref(), &options.model),
            (Some("codex"), &None)
        );
        options.take("--model", "gpt-6").expect("model");
        options.take("--bot-agent", "codex").expect("the same one");
        assert_eq!(options.model.as_deref(), Some("gpt-6"));
        options.take("--bot-agent", "bot").expect("its own");
        assert_eq!((&options.agent, &options.model), (&None, &None));
        assert!(options.take("--bot-agent", "pi").is_err());
    }

    #[test]
    fn only_a_model_an_effort_and_directories_are_taken_as_extra_arguments() {
        let takes = |agent, text| extra_arguments(agent, text);
        assert_eq!(
            takes("claude", "--model opus --add-dir '/a b' --effort=high"),
            Ok(["--model", "opus", "--add-dir", "/a b", "--effort=high"]
                .map(str::to_owned)
                .to_vec())
        );
        assert!(takes("codex", "-c model_reasoning_effort=high").is_ok());
        for (agent, text) in [
            ("claude", "--dangerously-skip-permissions"),
            ("claude", "do this"),
            ("claude", "-- --model x"),
            ("claude", "--model"),
            ("claude", "--model --effort high"),
            ("claude", "--model 'unclosed"),
            ("claude", "--model a\n--effort b"),
            ("codex", "-c sandbox_mode=danger-full-access"),
        ] {
            assert!(takes(agent, text).is_err(), "{agent} {text}");
        }
    }

    #[test]
    fn what_needs_a_new_agent_does_not_go_with_a_terminal_that_is_used_again() {
        let mut options = RunOptions::default();
        assert!(options.checked("claude", true).is_ok());
        options.model = Some("opus".to_owned());
        assert!(options.checked("claude", true).is_err());
        assert!(options.checked("claude", false).is_ok());
        options.timezone = Some("Mars/Olympus".to_owned());
        assert!(options.checked("claude", false).is_err());
        options.timezone = Some("Asia/Tokyo".to_owned());
        options.effort = Some("high".to_owned());
        assert_eq!(
            options.launch_arguments("codex").expect("codex"),
            ["-m", "opus", "-c", "model_reasoning_effort=high"]
        );
        assert_eq!(
            workspace_name("Nightly: tidy!", 0),
            "auto-nightly-tidy-19700101T0000"
        );
    }
}
