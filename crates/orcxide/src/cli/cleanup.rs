//! `orcxide workspace cleanup ...`: the automatic cleanup rules, from the command line.
//!
//! The commands and their notes follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/cli/specs/workspace-cleanup.ts`. Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use orcxide_core::{
    Changes, Places, Removal, ReviewNotes, State, base_ref, landed, running, state, whole_loss,
};
use orcxide_protocol::{ConnectError, runtime_directory};
use serde_json::{Value, json};
use toml_edit::{DocumentMut, Item, Table, value};

use super::orca::{Call, Failure, Reply, SPEC, Spec, confirmed};
use super::repositories;
use crate::automations::Store;
use crate::backend::{Change, Client, Repositories};
use crate::cleanup_rules::{Facts, Kept, Made, Reason, evaluate};
use crate::config::{CleanupConfig, Config};
use crate::saved::Saved;

const UNCHANGED: &str = "Rules are changed in the settings or with `workspace cleanup rules set`; this command never changes them.";
/// The rules that `rules set` takes, each with its key in the configuration.
const RULES: [(&str, &str); 6] = [
    ("inactive", "enabled"),
    ("merged", "merged"),
    ("unchanged", "unchanged"),
    ("bot-workspaces", "bot_workspaces"),
    ("automation-runs", "automation_runs"),
    ("orchestration-workers", "orchestration_workers"),
];
const ASKED: &str = "Agents: run this only when the user explicitly asks for it.";

pub const SPECS: &[Spec] = &[
    Spec {
        path: "workspace cleanup rules",
        summary: "Read the automatic cleanup rules",
        usage: "workspace cleanup rules [--json]",
        notes: &["Read-only. What differs for one repository still applies."],
        run: rules,
        ..SPEC
    },
    Spec {
        path: "workspace cleanup rules set",
        summary: "Turn an automatic cleanup rule on or off",
        usage: "workspace cleanup rules set --rule RULE --on|--off [--force] [--json]",
        flags: "rule on off force",
        switches: "on off force",
        notes: &[
            ASKED,
            "The rules are inactive, merged, unchanged, bot-workspaces, automation-runs and orchestration-workers.",
            "Turning one on lets an open window remove worktrees by itself, so it is refused without --force.",
        ],
        run: set,
        ..SPEC
    },
    Spec {
        path: "workspace cleanup preview",
        summary: "Show what the cleanup rules would remove now, and why the rest stay",
        usage: "workspace cleanup preview [--json]",
        notes: &["Removes nothing.", UNCHANGED],
        run: preview,
        ..SPEC
    },
    Spec {
        path: "workspace cleanup run",
        summary: "Run the cleanup rules now and print what was removed, kept and failed",
        usage: "workspace cleanup run [--force] [--json]",
        flags: "force",
        switches: "force",
        notes: &[
            ASKED,
            UNCHANGED,
            "Each workspace is checked again right before it is removed, and nothing is forced on git. With no rule on, nothing is removed.",
        ],
        run: run_rules,
        ..SPEC
    },
    Spec {
        path: "workspace cleanup report",
        summary: "Show the last cleanup runs and when the next one is due",
        usage: "workspace cleanup report [--json]",
        notes: &[UNCHANGED],
        run: report,
        ..SPEC
    },
];

/// Where the commands read and write.
struct World {
    repositories: Repositories,
    rules: CleanupConfig,
    places: Places,
    /// None when no daemon runs, and so nothing is open.
    client: Option<Client>,
}

impl World {
    fn of_user() -> Result<Self, Failure> {
        let client = match runtime_directory().map(|directory| Client::connect(&directory)) {
            Some(Ok(client)) => Some(client),
            Some(Err(ConnectError::Absent(_))) | None => None,
            Some(Err(error)) => return Err(Failure::runtime(error.to_string())),
        };
        Ok(Self {
            repositories: repositories().map_err(Failure::runtime)?,
            rules: Config::load().map_err(Failure::runtime)?.cleanup,
            places: Places::of_user()
                .ok_or_else(|| Failure::runtime("there is no home directory"))?,
            client,
        })
    }

    fn log(&self) -> PathBuf {
        self.places.registry.with_file_name("cleanup.log")
    }

    /// The directories that something of the user is in: tabs, agents that sleep, terminals, programs, review
    /// notes and drafts. What cannot be read stops the command, so that nothing is taken for unused.
    fn used(&self, worktrees: &[PathBuf]) -> Result<Vec<PathBuf>, Failure> {
        let mut used: Vec<PathBuf> = running(worktrees)
            .into_iter()
            .filter(|(_, running)| running.processes > 0)
            .map(|(path, _)| path)
            .collect();
        if let Some(client) = &self.client {
            let terminals = client.terminals().map_err(Failure::runtime)?;
            used.extend(terminals.into_iter().filter_map(|t| t.working_directory));
            if let Some(layout) = client.layout().map_err(Failure::runtime)? {
                let saved: Saved = serde_json::from_str(&layout).map_err(Failure::runtime)?;
                let beside = saved.windows.into_iter().flat_map(|w| w.workspaces);
                let open = saved
                    .workspaces
                    .into_iter()
                    .chain(beside)
                    .filter(|w| !w.tabs.is_empty() || !w.asleep.is_empty());
                used.extend(open.filter_map(|w| w.path));
            }
        }
        let notes = ReviewNotes::beside(&self.places.registry)
            .read()
            .map_err(Failure::runtime)?;
        used.extend(
            notes
                .into_iter()
                .filter(|(_, notes)| !notes.is_empty())
                .map(|(path, _)| path),
        );
        used.extend(drafted(&self.places.registry.with_file_name("drafts"))?);
        Ok(used)
    }

    /// Every worktree that could go, with why it stays.
    fn look(&self) -> Result<Vec<Found>, Failure> {
        let projects = self.repositories.list();
        let worktrees: Vec<PathBuf> = projects
            .iter()
            .flat_map(|p| p.worktrees.iter().map(|w| w.path.clone()))
            .collect();
        let used = self.used(&worktrees)?;
        let beside = self.places.registry.parent().map(Path::to_path_buf);
        let made = beside.map_or_else(Vec::new, |directory| {
            let store = Store::new(directory);
            // What a worker was made it for says more than a run does.
            let mut made = crate::cli::made_worktrees(&store);
            made.extend(
                store
                    .finished_worktrees()
                    .into_iter()
                    .map(|path| (path, Made::Automation)),
            );
            made
        });
        Ok(projects
            .iter()
            .flat_map(|project| {
                let repository = &project.repository.path;
                let (used, made) = (&used, &made);
                // The primary checkout and folders stay.
                project.worktrees.iter().skip(1).map(move |worktree| {
                    let rules = self.rules.rules(repository);
                    let base = base_ref(repository).ok();
                    let found = base
                        .as_ref()
                        .and_then(|base| state(&worktree.path, base).ok());
                    // Asked only of a branch with commits, which the others have none of.
                    let in_base = found.is_some_and(|s| s.ahead > 0)
                        && base.is_some_and(|base| landed(&worktree.path, &base));
                    let folder = project.task_folders.get(&worktree.path);
                    let held = whole_loss(folder, &worktree.path);
                    // `loss` also sees untracked files that the settings of git hide from `state`.
                    let hidden = held
                        .as_ref()
                        .is_some_and(|l| !l.changed.is_empty() || !l.untracked.is_empty());
                    let pinned = project.details.get(&worktree.path);
                    let facts = Facts {
                        pinned: pinned.is_some_and(|d| d.pinned),
                        in_use: used.iter().any(|path| path.starts_with(&worktree.path)),
                        state: found.map(|found| State {
                            changed: found.changed || hidden,
                            ..found
                        }),
                        loss: held.as_ref(),
                        landed: in_base,
                        made: made
                            .iter()
                            .find(|(path, _)| *path == worktree.path)
                            .map(|&(_, made)| made),
                    };
                    Found {
                        repository: repository.clone(),
                        path: worktree.path.clone(),
                        branch: worktree.branch.clone(),
                        judged: evaluate(rules, &facts),
                        ignored: held.map_or_default(|loss| loss.ignored.len()),
                    }
                })
            })
            .collect())
    }
}

struct Found {
    repository: PathBuf,
    path: PathBuf,
    branch: Option<String>,
    /// The rule that removes it, or why it stays.
    judged: Result<Reason, Kept>,
    ignored: usize,
}

impl Found {
    const fn goes(&self) -> bool {
        self.judged.is_ok()
    }

    const fn why(&self) -> &'static str {
        match self.judged {
            Ok(Reason::BotWorkspace) => "a finished workspace of a bot",
            Ok(Reason::Merged) => "merged into the base",
            Ok(Reason::AutomationRun) => "a finished workspace of an automation",
            Ok(Reason::OrchestrationWorker) => "a finished workspace of a worker",
            Ok(Reason::Unchanged) => "unchanged",
            Ok(Reason::Inactive) => "inactive",
            Err(Kept::RulesOff) => "rule off",
            Err(Kept::Pinned) => "pinned",
            Err(Kept::NoRuleMatched) => "no rule matches",
            Err(Kept::Waiting(..) | Kept::RecentlyActive) => "used too recently",
            Err(Kept::InUse) => "in use",
            Err(Kept::Unknown) => "git cannot say what it holds",
            Err(Kept::Changes) => "uncommitted changes",
            Err(Kept::Unmerged) => "commits not merged",
            Err(Kept::Ignored) => "ignored files",
        }
    }

    fn record(&self) -> Value {
        json!({"worktree": self.path, "branch": self.branch, "removes": self.goes(), "reason": self.why()})
    }
}

/// The files and workspaces that have drafts.
fn drafted(directory: &Path) -> Result<Vec<PathBuf>, Failure> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Failure::runtime(error)),
    };
    let mut held = Vec::new();
    for entry in entries {
        let file = entry.map_err(Failure::runtime)?.path();
        if file.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let text = fs::read(&file).map_err(Failure::runtime)?;
        let draft: Value = serde_json::from_slice(&text).map_err(Failure::runtime)?;
        let paths = ["workspace", "path"].map(|name| draft[name].as_str().map(PathBuf::from));
        held.extend(paths.into_iter().flatten());
    }
    Ok(held)
}

fn rules(_: &Call) -> Result<Reply, Failure> {
    let rules = Config::load().map_err(Failure::runtime)?.cleanup;
    Ok(said(&rules))
}

fn said(rules: &CleanupConfig) -> Reply {
    let on = |enabled| if enabled { "on" } else { "off" };
    let mut text = format!(
        "inactive: {}, after {} idle days, ignored files {}",
        on(rules.enabled),
        rules.idle_days,
        if rules.delete_ignored {
            "are deleted"
        } else {
            "keep a worktree"
        },
    );
    text.extend([
        "\nmerged: ",
        on(rules.merged),
        "\nunchanged: ",
        on(rules.unchanged),
        ", after ",
        &rules.unchanged_days.to_string(),
        " days\nbot-workspaces: ",
        on(rules.bot_workspaces),
        "\nautomation-runs: ",
        on(rules.automation_runs),
        "\norchestration-workers: ",
        on(rules.orchestration_workers),
    ]);
    for repository in rules.repositories.keys() {
        let own = rules.rules(repository);
        text.push_str("\n  ");
        text.push_str(&repository.display().to_string());
        let set = [
            own.inactive.is_some(),
            own.merged,
            own.unchanged.is_some(),
            own.bot_workspaces,
            own.automation_runs,
            own.orchestration_workers,
        ];
        let names = RULES.iter().zip(set).filter(|(_, set)| *set);
        let names: Vec<&str> = names.map(|((name, _), _)| *name).collect();
        let names = if names.is_empty() {
            "off".to_owned()
        } else {
            names.join(", ")
        };
        text.extend([": ", &names]);
    }
    Reply {
        result: json!({"rules": rules}),
        text,
    }
}

fn set(call: &Call) -> Result<Reply, Failure> {
    let file = Config::user_file().ok_or_else(|| Failure::runtime("there is no home directory"))?;
    set_in(call, &file)
}

fn set_in(call: &Call, file: &Path) -> Result<Reply, Failure> {
    let rule = call.required("rule")?;
    let Some(&(rule, key)) = RULES.iter().find(|(name, _)| *name == rule) else {
        return Err(Failure::argument(
            "The rules are inactive, merged, unchanged, bot-workspaces, automation-runs and orchestration-workers.",
        ));
    };
    let on = call.has("on");
    if on == call.has("off") {
        return Err(Failure::argument("Pass exactly one of --on and --off."));
    }
    if on {
        confirmed(
            call,
            "every worktree that the rule matches, with its merged branch and ignored files, once a window is open",
        )?;
    }
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(Failure::runtime(error)),
    };
    let mut document: DocumentMut = text.parse().map_err(Failure::runtime)?;
    document
        .entry("cleanup")
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| Failure::runtime("cleanup is not a table"))?
        .insert(key, value(on));
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory).map_err(Failure::runtime)?;
    }
    fs::write(file, document.to_string()).map_err(Failure::runtime)?;
    Ok(Reply {
        result: json!({"rule": rule, "enabled": on}),
        text: format!("{rule} is {}.", if on { "on" } else { "off" }),
    })
}

fn preview(_: &Call) -> Result<Reply, Failure> {
    Ok(previewed(&World::of_user()?.look()?))
}

fn previewed(found: &[Found]) -> Reply {
    let lines: Vec<String> = found
        .iter()
        .map(|f| {
            let mark = if f.goes() { "remove" } else { "keep" };
            format!("{mark}\t{}\t{}", f.path.display(), f.why())
        })
        .collect();
    Reply {
        result: json!({"workspaces": found.iter().map(Found::record).collect::<Vec<_>>()}),
        text: if lines.is_empty() {
            "There is no worktree that could go.".to_owned()
        } else {
            lines.join("\n")
        },
    }
}

fn run_rules(call: &Call) -> Result<Reply, Failure> {
    remove(call, &World::of_user()?)
}

fn remove(call: &Call, world: &World) -> Result<Reply, Failure> {
    let matching: Vec<Found> = world.look()?.into_iter().filter(Found::goes).collect();
    if !matching.is_empty() {
        let lost: Vec<String> = matching
            .iter()
            .map(|f| {
                let branch = f.branch.as_deref().unwrap_or("no branch");
                format!(
                    "the worktree {} ({branch}), its branch when merged, and {} ignored files",
                    f.path.display(),
                    f.ignored
                )
            })
            .collect();
        confirmed(call, &lost.join("; "))?;
    }
    let (mut removed, mut kept, mut failed) = (Vec::new(), Vec::new(), Vec::new());
    for agreed in matching {
        // The ones before may have taken long, and someone may have started to use it since.
        if !world
            .look()?
            .iter()
            .any(|f| f.path == agreed.path && f.goes())
        {
            kept.push(agreed.path);
            continue;
        }
        let change = Change::Remove {
            repository: agreed.repository,
            path: agreed.path.clone(),
            how: Removal {
                archive_must_succeed: false,
                force: false,
                delete_branch: true,
                skip_archive: false,
                changes: Changes::Keep,
            },
        };
        match world.repositories.change(change) {
            Ok(_) => {
                write_log(&world.log(), &agreed.path);
                removed.push(agreed.path);
            }
            Err(problem) => failed.push(format!("{}: {problem}", agreed.path.display())),
        }
    }
    let lines: Vec<String> = removed
        .iter()
        .map(|path| format!("removed {}", path.display()))
        .chain(kept.iter().map(|path| format!("kept {}", path.display())))
        .chain(failed.iter().map(|failure| format!("failed {failure}")))
        .collect();
    Ok(Reply {
        result: json!({"removed": removed, "kept": kept, "failed": failed}),
        text: if lines.is_empty() {
            "Nothing was removed.".to_owned()
        } else {
            lines.join("\n")
        },
    })
}

/// As the window writes it.
fn write_log(file: &Path, path: &Path) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let written = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut log| writeln!(log, "{now} removed {}", path.display()));
    if let Err(error) = written {
        eprintln!("orcxide: {}: {error}", file.display());
    }
}

fn report(_: &Call) -> Result<Reply, Failure> {
    let places = Places::of_user().ok_or_else(|| Failure::runtime("there is no home directory"))?;
    let log = fs::read_to_string(places.registry.with_file_name("cleanup.log")).unwrap_or_default();
    let lines: Vec<&str> = log.lines().collect();
    let last = &lines[lines.len().saturating_sub(20)..];
    let due = "The rules run every hour while a window is open.";
    Ok(Reply {
        result: json!({"log": last, "schedule": due}),
        text: last
            .iter()
            .copied()
            .chain([due])
            .collect::<Vec<_>>()
            .join("\n"),
    })
}

#[cfg(test)]
mod tests;
