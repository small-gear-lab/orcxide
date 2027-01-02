//! `orcxide skills`: the skills that this program brings for the agents.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/specs/skills.ts` and
//! `src/cli/skills/`. The guides in `bundled/` say for themselves where they come from.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use orcxide_core::{Reader, SkillRoots, skills};
use serde_json::{Value, json};

use super::orca::{Call, Failure, Reply, SPEC, Spec, confirmed};

mod work_notes;

/// A skill that this program brings.
pub struct Bundled {
    pub name: &'static str,
    /// What `skills get` prints.
    guide: &'static str,
    /// What is written where an agent looks: a stub that loads the guide, or the guide itself.
    installed: &'static str,
    references: &'static [(&'static str, &'static str)],
}

pub const BUNDLED: [Bundled; 5] = [
    Bundled {
        name: "orcxide-cli",
        guide: include_str!("SKILL.md"),
        installed: include_str!("SKILL.md"),
        references: &[
            ("automations", include_str!("bundled/automations.md")),
            ("items", include_str!("bundled/items.md")),
            ("google", include_str!("bundled/google.md")),
            ("google-setup", include_str!("bundled/google-setup.md")),
        ],
    },
    Bundled {
        name: "orchestration",
        guide: include_str!("bundled/orchestration.md"),
        installed: include_str!("bundled/orchestration-stub.md"),
        references: &[
            (
                "coordinator-loop",
                include_str!("bundled/coordinator-loop.md"),
            ),
            (
                "messaging-and-gates",
                include_str!("bundled/messaging-and-gates.md"),
            ),
            (
                "recovery-and-cleanup",
                include_str!("bundled/recovery-and-cleanup.md"),
            ),
        ],
    },
    Bundled {
        name: "linear-tickets",
        guide: include_str!("bundled/linear-tickets.md"),
        installed: include_str!("bundled/linear-tickets.md"),
        references: &[],
    },
    Bundled {
        name: "jira-tickets",
        guide: include_str!("bundled/jira-tickets.md"),
        installed: include_str!("bundled/jira-tickets.md"),
        references: &[],
    },
    Bundled {
        name: "orcxide-computer-use",
        guide: include_str!("bundled/computer-use.md"),
        installed: include_str!("bundled/computer-use-stub.md"),
        references: &[],
    },
];

/// Beside an installed skill: what was written there, to tell a change by hand from an older version.
pub const RECORD: &str = ".orcxide-skill";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Install,
    Update,
    Current,
    /// Changed by hand, or not written by this program.
    Modified,
    /// A link that someone made: never written through.
    Linked,
}

impl Action {
    const fn name(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Update => "update",
            Self::Current => "up-to-date",
            Self::Modified => "modified",
            Self::Linked => "linked",
        }
    }
}

/// One skill in one directory, and what is to be done there.
#[derive(Debug, Clone)]
pub struct Place {
    pub name: &'static str,
    pub directory: PathBuf,
    pub action: Action,
    text: &'static str,
}

/// FNV-1a, which is the same in every build of this program.
pub fn hash(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// What of `skill` would be written now.
pub fn offered(skill: &Bundled) -> String {
    hash(skill.installed)
}

fn looked_at(skill: &Bundled, skills: &Path) -> Place {
    let directory = skills.join(skill.name);
    let file = directory.join("SKILL.md");
    let linked = directory.is_symlink() || file.is_symlink();
    let action = match std::fs::read(&file) {
        _ if linked => Action::Linked,
        Ok(there) if there == skill.installed.as_bytes() => Action::Current,
        Ok(there) => {
            let written = std::fs::read_to_string(directory.join(RECORD)).ok();
            let untouched = String::from_utf8(there)
                .is_ok_and(|there| written.is_some_and(|written| written.trim() == hash(&there)));
            if untouched {
                Action::Update
            } else {
                Action::Modified
            }
        }
        Err(_) if file.exists() => Action::Modified,
        Err(_) => Action::Install,
    };
    Place {
        name: skill.name,
        directory,
        action,
        text: skill.installed,
    }
}

/// What installing `skills` into each of the directories would do.
pub fn plan(skills: &[&Bundled], directories: &[PathBuf]) -> Vec<Place> {
    directories
        .iter()
        .flat_map(|directory| skills.iter().map(|skill| looked_at(skill, directory)))
        .collect()
}

/// Where the copies that were changed by hand are kept once they are replaced: outside every folder of skills,
/// which agents would load, and outside every project. As `bundledSkillBackupDirectory` in
/// `src/main/skills/bundled-skill-install/bundled-skill-folder-swap.ts` of Orca (<https://github.com/stablyai/orca>),
/// commit 219953a35e, Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
pub fn backups(roots: &SkillRoots) -> PathBuf {
    let agents = roots.shared.parent().unwrap_or(&roots.shared);
    agents.join(".orcxide-skill-backups")
}

/// Write one of them, and give where the copy that was changed by hand went. A link is left as it is.
pub fn write(place: &Place, backups: &Path) -> std::io::Result<Option<PathBuf>> {
    if place.action == Action::Linked {
        return Ok(None);
    }
    let file = place.directory.join("SKILL.md");
    let kept = if place.action == Action::Modified {
        Some(back_up(place.name, &file, backups)?)
    } else {
        None
    };
    std::fs::create_dir_all(&place.directory)?;
    std::fs::write(file, place.text)?;
    std::fs::write(place.directory.join(RECORD), hash(place.text))?;
    Ok(kept)
}

/// Copy `file` into a directory of its own among `backups`, which only the owner reads.
fn back_up(name: &str, file: &Path, backups: &Path) -> std::io::Result<PathBuf> {
    let now = jiff::Timestamp::now().as_nanosecond();
    let mut private = std::fs::DirBuilder::new();
    private.recursive(true).mode(0o700);
    private.create(backups)?;
    let mut number = 0;
    let directory = loop {
        let directory = backups.join(format!("{name}-{now}-{number}"));
        match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
            made => break made.map(|()| directory)?,
        }
    };
    std::fs::copy(file, directory.join("SKILL.md"))?;
    Ok(directory)
}

/// The agents that do not read `.agents/skills`, as in `src/shared/skills/installation/skill-install-providers.ts`
/// of Orca.
const APART: [&str; 10] = [
    "cursor",
    "continue",
    "trae",
    "grok",
    "aug",
    "zcode",
    "codebuddy",
    "kiro",
    "antigravity",
    "openclaude",
];

/// Link the skills that are in the shared folder into the folder of each such agent that is on this computer. What
/// is there already is left as it is.
pub fn link(roots: &SkillRoots, places: &[Place]) -> std::io::Result<()> {
    let shared = places
        .iter()
        .filter(|place| place.directory.parent() == Some(&roots.shared));
    for place in shared {
        for source in &roots.others {
            let theirs = APART.contains(&source.agent)
                && !source.path.ends_with("antigravity-cli/skills")
                && !source.path.ends_with(".cursor/skills-cursor");
            // The directory of the agent says that it is there.
            if !theirs || !source.path.parent().is_some_and(Path::is_dir) {
                continue;
            }
            let link = source.path.join(place.name);
            if link.symlink_metadata().is_err() {
                std::fs::create_dir_all(&source.path)?;
                std::os::unix::fs::symlink(&place.directory, link)?;
            }
        }
    }
    Ok(())
}

fn named(name: &str) -> Result<&'static Bundled, Failure> {
    BUNDLED
        .iter()
        .find(|skill| skill.name == name)
        .ok_or_else(|| {
            let known: Vec<&str> = BUNDLED.iter().map(|skill| skill.name).collect();
            Failure::argument(format!(
                "Unknown skill {name}. Bundled skills: {}.",
                known.join(", ")
            ))
        })
}

fn names() -> Reply {
    let names: Vec<&str> = BUNDLED.iter().map(|skill| skill.name).collect();
    Reply {
        result: json!({"skills": names}),
        text: names.join("\n"),
    }
}

/// The name of a reference, however the guide spells it.
fn reference_name(given: &str) -> &str {
    let name = given.strip_prefix("references/").unwrap_or(given);
    name.strip_suffix(".md").unwrap_or(name)
}

fn get(call: &Call) -> Result<Reply, Failure> {
    let skill = named(call.required("topic")?)?;
    let references: Vec<&str> = skill.references.iter().map(|(name, _)| *name).collect();
    let content = if call.has("references") {
        references.join("\n")
    } else if let Some(wanted) = call.optional("reference") {
        let found = skill
            .references
            .iter()
            .find(|(name, _)| *name == reference_name(wanted));
        found.map(|(_, text)| (*text).to_owned()).ok_or_else(|| {
            Failure::argument(format!(
                "Unknown reference {wanted}. References of {}: {}.",
                skill.name,
                references.join(", ")
            ))
        })?
    } else {
        let mut guide = skill.guide.to_owned();
        if call.has("full") {
            for (name, text) in skill.references {
                let _ = write!(guide, "\n---\n\nreferences/{name}.md\n\n{text}");
            }
        }
        match work_note(skill.name) {
            Some(note) => format!("{note}\n\n{guide}"),
            None => guide,
        }
    };
    Ok(Reply {
        result: json!({"topic": skill.name, "content": content}),
        text: content,
    })
}

/// What to say before the guide `topic` to the bot that reads it.
fn work_note(topic: &str) -> Option<String> {
    let folder = std::env::var(crate::launch::BOT_VARIABLE).ok()?;
    let bots = crate::launch::bots_of_user()?;
    let bot = bots.get(&folder).ok()?;
    work_notes::note(bot.settings.work.over(bots.work_choices()), topic)
}

/// Where the skills go: of the user, or of the repository here.
fn directories(roots: &SkillRoots, call: &Call) -> Result<Vec<PathBuf>, Failure> {
    let asked: Vec<&str> = call
        .all("agent")
        .into_iter()
        .flat_map(|names| names.split(','))
        .collect();
    let mut readers = Vec::new();
    for agent in &asked {
        readers.push(match *agent {
            "claude" => Reader::Claude,
            "codex" | "universal" => Reader::Shared,
            other => {
                return Err(Failure::argument(format!(
                    "Unknown agent {other}. Use claude, codex or universal."
                )));
            }
        });
    }
    let local = call.has("local");
    if readers.is_empty() {
        readers.push(Reader::Shared);
        // A project is only linked into the folders it has.
        if !local || call.here.join(".claude").is_dir() {
            readers.push(Reader::Claude);
        }
    }
    let mut found: Vec<PathBuf> = readers
        .into_iter()
        .map(|reader| {
            if local {
                call.here.join(reader.in_a_project())
            } else {
                roots.of(reader).to_path_buf()
            }
        })
        .collect();
    found.sort();
    found.dedup();
    Ok(found)
}

fn row(place: &Place) -> Value {
    json!({"name": place.name, "path": place.directory, "action": place.action.name()})
}

fn moved_to(path: &Path) -> String {
    format!("Old copy moved to: {}", path.display())
}

fn install(roots: &SkillRoots, call: &Call) -> Result<Reply, Failure> {
    let mut wanted: Vec<&Bundled> = Vec::new();
    for name in call.all("skill") {
        wanted.push(named(name)?);
    }
    if call.has("all") {
        wanted = BUNDLED.iter().collect();
    }
    if wanted.is_empty() {
        return Ok(names());
    }
    let places = plan(&wanted, &directories(roots, call)?);
    let dry = call.has("dry-run");
    let modified: Vec<String> = places
        .iter()
        .filter(|place| place.action == Action::Modified)
        .map(|place| place.directory.join("SKILL.md").display().to_string())
        .collect();
    if !dry && !modified.is_empty() {
        confirmed(
            call,
            &format!("the changes made by hand to {}", modified.join(", ")),
        )?;
    }
    let mut moved = Vec::new();
    if !dry {
        for place in places
            .iter()
            .filter(|place| place.action != Action::Current)
        {
            moved.extend(write(place, &backups(roots)).map_err(|error| {
                Failure::runtime(format!("{}: {error}", place.directory.display()))
            })?);
        }
        // Into a repository nothing is linked.
        if !call.has("local") {
            link(roots, &places).map_err(|error| Failure::runtime(error.to_string()))?;
        }
    }
    let mut lines: Vec<String> = places
        .iter()
        .map(|p| format!("{}  {}  {}", p.action.name(), p.name, p.directory.display()))
        .collect();
    lines.extend(moved.iter().map(|path| moved_to(path)));
    Ok(Reply {
        result: json!({"dryRun": dry, "skills": places.iter().map(row).collect::<Vec<_>>(),
            "backups": moved}),
        text: lines.join("\n"),
    })
}

const fn reader_name(reader: Reader) -> &'static str {
    match reader {
        Reader::Claude => "claude",
        Reader::Codex => "codex",
        Reader::Shared => "universal",
    }
}

/// The skills that are there for the agents, of the user and of the project at `project`.
fn installed(roots: &SkillRoots, project: Option<&Path>) -> Reply {
    let found = skills(roots, project);
    let rows: Vec<Value> = found
        .iter()
        .map(|skill| {
            json!({"id": skill.path, "name": skill.name, "description": skill.description,
                "providers": [reader_name(skill.reader)],
                "sourceKind": if skill.of_project { "repo" } else { "home" }})
        })
        .collect();
    let text = if found.is_empty() {
        "No installed skills found.".to_owned()
    } else {
        found
            .iter()
            .map(|skill| {
                let description = match skill.description.as_str() {
                    "" => "No description",
                    said => said,
                };
                let place = if skill.of_project { "Project" } else { "Home" };
                format!(
                    "{} ({})\n  {description}\n  {place} ({})",
                    skill.name,
                    skill.path.display(),
                    reader_name(skill.reader)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    Reply {
        result: json!({"skills": rows}),
        text,
    }
}

/// Bring the skills of orcxide that are installed to what this program brings; none is added.
fn update(roots: &SkillRoots, call: &Call) -> Result<Reply, Failure> {
    let asked = call.all("skill");
    if call.has("all") && !asked.is_empty() {
        return Err(Failure::argument("Use either --all or --skill, not both."));
    }
    let mut wanted: Vec<&Bundled> = Vec::new();
    for name in &asked {
        wanted.push(named(name)?);
    }
    if call.has("all") {
        wanted = BUNDLED.iter().collect();
    }
    if wanted.is_empty() {
        let mut lines = vec!["Choose one or more skills to update:".to_owned()];
        lines.extend(BUNDLED.iter().map(|skill| format!("  {}", skill.name)));
        lines.push(String::new());
        lines.push("Usage: orcxide skills update --skill <name> [--skill <name> ...]".to_owned());
        lines.push("   or: orcxide skills update --all".to_owned());
        return Ok(Reply {
            text: lines.join("\n"),
            ..names()
        });
    }
    let places: Vec<Place> = plan(&wanted, &directories(roots, call)?)
        .into_iter()
        .filter(|place| place.action != Action::Install)
        .collect();
    let dry = call.has("dry-run");
    let force = call.has("force");
    let replaced =
        |place: &Place| place.action == Action::Update || force && place.action == Action::Modified;
    let mut moved = Vec::new();
    if !dry {
        for place in places.iter().filter(|place| replaced(place)) {
            moved.extend(write(place, &backups(roots)).map_err(|error| {
                Failure::runtime(format!("{}: {error}", place.directory.display()))
            })?);
        }
    }
    let mut lines: Vec<String> = places
        .iter()
        .map(|p| format!("{}  {}  {}", p.action.name(), p.name, p.directory.display()))
        .collect();
    lines.extend(moved.iter().map(|path| moved_to(path)));
    let missing: Vec<&str> = wanted
        .iter()
        .map(|skill| skill.name)
        .filter(|name| !call.has("all") && !places.iter().any(|place| place.name == *name))
        .collect();
    lines.extend(missing.iter().map(|name| {
        format!("{name}: not installed, so skipped. Install it with: orcxide skills install --skill {name}")
    }));
    if lines.is_empty() {
        lines.push(
            "No orcxide skills are installed here, so there is nothing to update.".to_owned(),
        );
    }
    if !force && places.iter().any(|place| place.action == Action::Modified) {
        lines.push(String::new());
        lines
            .push("Rerun with --force to replace the copies that were changed by hand.".to_owned());
    }
    Ok(Reply {
        result: json!({"dryRun": dry, "skills": places.iter().map(row).collect::<Vec<_>>(),
            "notInstalled": missing, "backups": moved}),
        text: lines.join("\n"),
    })
}

fn of_user() -> Result<SkillRoots, Failure> {
    SkillRoots::of_user().ok_or_else(|| Failure::runtime("there is no home directory"))
}

pub const SPECS: &[Spec] = &[
    Spec {
        path: "skills list",
        summary: "List the skills that orcxide brings",
        usage: "skills list [--json]",
        run: |_| Ok(names()),
        ..SPEC
    },
    Spec {
        path: "skills get",
        aliases: &["skills show"],
        summary: "Print a version-matched skill guide as Markdown",
        usage: "skills get <topic> [--full | --reference <name> | --references] [--json]",
        flags: "topic full reference references",
        switches: "full references",
        positional: &["topic"],
        examples: &[
            "orcxide skills get orchestration --full",
            "orcxide skills get orchestration --reference recovery-and-cleanup",
        ],
        run: get,
        ..SPEC
    },
    Spec {
        path: "skills install",
        summary: "Install the skills that orcxide brings for the agents",
        usage: "skills install [--skill <name>]... [--all] [--agent <claude|codex|universal>] [--local] [--force] [--dry-run] [--json]",
        flags: "skill all agent local force dry-run",
        switches: "all local force dry-run",
        notes: &[
            "Writes into the skills of Claude Code and the shared .agents/skills; --local into those of this project.",
            "A skill that was changed by hand is not replaced without --force.",
        ],
        examples: &["orcxide skills install --all"],
        run: |call| install(&of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "skills update",
        summary: "Update the installed skills of orcxide to the version this program brings",
        usage: "skills update [--skill <name>]... [--all] [--agent <claude|codex|universal>] [--local] [--force] [--dry-run] [--json]",
        flags: "skill all agent local force dry-run",
        switches: "all local force dry-run",
        notes: &[
            "Only where a skill is already; it never adds one. Use `orcxide skills install` for that.",
            "A skill that was changed by hand is left as it is without --force.",
        ],
        examples: &[
            "orcxide skills update --all",
            "orcxide skills update --skill orcxide-cli --dry-run",
        ],
        run: |call| update(&of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "skills installed",
        summary: "List the skills that are installed for the agents",
        usage: "skills installed [--json]",
        run: |call| Ok(installed(&of_user()?, Some(call.here))),
        ..SPEC
    },
];

#[cfg(test)]
mod tests {
    use super::super::orca::test_call;
    use super::*;

    fn roots(name: &str) -> SkillRoots {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).expect("directory");
        SkillRoots {
            claude: root.join("claude"),
            codex: root.join("codex"),
            shared: root.join("shared"),
            others: Vec::new(),
        }
    }

    fn run(roots: &SkillRoots, command: &str, words: &[&str]) -> Result<Reply, Failure> {
        let here = std::env::temp_dir();
        let call = test_call(command, &here, words);
        match command {
            "skills get" => get(&call),
            "skills update" => update(roots, &call),
            _ => install(roots, &call),
        }
    }

    #[test]
    fn the_guides_and_their_references_are_printed() {
        // Another word would open the window.
        assert!(crate::cli::COMMANDS.contains(&"skills"));
        let roots = roots("guides");
        for skill in &BUNDLED {
            assert!(skill.installed.starts_with("---\nname: "), "{}", skill.name);
            assert!(skill.installed.contains(&format!("name: {}\n", skill.name)));
        }
        let full = run(&roots, "skills get", &["orchestration", "--full"]).expect("full");
        assert!(full.text.contains("references/recovery-and-cleanup.md"));
        let words = [
            "orchestration",
            "--reference",
            "references/coordinator-loop.md",
        ];
        let one = run(&roots, "skills get", &words).expect("one");
        assert!(one.text.contains("# Coordinator loop"));
        assert!(run(&roots, "skills get", &["nothing"]).is_err());
    }

    /// The commands that the guides give are commands of this program.
    #[test]
    fn the_guides_name_only_commands_that_exist() {
        let paths: Vec<&str> = super::super::orchestration::SPECS
            .iter()
            .flat_map(|spec| std::iter::once(spec.path).chain(spec.aliases.iter().copied()))
            .collect();
        for skill in &BUNDLED {
            let texts = skill.references.iter().map(|(_, text)| *text);
            for text in texts.chain([skill.guide]) {
                for (_, after) in text
                    .match_indices("orchestration ")
                    .map(|(at, word)| (at, &text[at + word.len()..]))
                {
                    let command: String = after
                        .chars()
                        .take_while(|c| c.is_ascii_lowercase() || *c == '-')
                        .collect();
                    let called = text.contains(&format!("orchestration {command} --"));
                    assert!(
                        !called || paths.contains(&format!("orchestration {command}").as_str()),
                        "{command} in {}",
                        skill.name
                    );
                }
            }
        }
    }

    /// The `computer` commands that the guide gives are commands of this program.
    #[test]
    fn the_computer_guide_names_only_commands_that_exist() {
        let paths: Vec<&str> = crate::cli::computer::specs::SPECS
            .iter()
            .map(|spec| spec.path)
            .chain(["computer screenshot"])
            .collect();
        let guide = BUNDLED[4].guide;
        let mut seen = 0;
        for (at, word) in guide.match_indices("\" computer ") {
            let name: String = guide[at + word.len()..]
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || *c == '-')
                .collect();
            assert!(
                paths.contains(&format!("computer {name}").as_str()),
                "{name}"
            );
            seen += 1;
        }
        assert!(seen > 10);
    }

    #[test]
    fn update_touches_only_what_is_installed_and_installed_lists_it() {
        let roots = roots("update");
        let none = run(&roots, "skills update", &["--all"]).expect("nothing");
        assert!(
            none.text
                .starts_with("No orcxide skills are installed here")
        );
        assert!(!roots.claude.exists(), "nothing was added");
        let two = [
            "--skill",
            "orchestration",
            "--skill",
            "jira-tickets",
            "--agent",
            "claude",
        ];
        run(&roots, "skills install", &two).expect("both of two --skill");
        let file = roots.claude.join("orchestration/SKILL.md");
        assert!(roots.claude.join("jira-tickets/SKILL.md").is_file());
        std::fs::write(&file, "mine").expect("write");
        let kept = run(&roots, "skills update", &["--all"]).expect("kept");
        assert!(kept.text.contains("--force"), "{}", kept.text);
        assert_eq!(std::fs::read_to_string(&file).expect("read"), "mine");
        run(&roots, "skills update", &["--all", "--force"]).expect("forced");
        assert_eq!(
            std::fs::read_to_string(&file).expect("read"),
            BUNDLED[1].installed
        );
        let listed = installed(&roots, None);
        assert_eq!(listed.result["skills"].as_array().expect("rows").len(), 2);
    }

    #[test]
    fn a_skill_changed_by_hand_is_not_replaced_without_force() {
        let roots = roots("install");
        let done = run(&roots, "skills install", &["--all"]).expect("install");
        assert_eq!(done.result["skills"].as_array().expect("rows").len(), 10);
        let file = roots.claude.join("orchestration/SKILL.md");
        // An older version that this program wrote is brought up to date.
        std::fs::write(&file, "older").expect("write");
        std::fs::write(
            roots.claude.join("orchestration").join(RECORD),
            hash("older"),
        )
        .expect("record");
        let words = ["--skill", "orchestration", "--agent", "claude"];
        let done = run(&roots, "skills install", &words).expect("update");
        assert_eq!(done.result["skills"][0]["action"], "update");

        std::fs::write(&file, "mine").expect("write");
        let other = roots.claude.join("jira-tickets/SKILL.md");
        std::fs::remove_file(&other).expect("removed");
        let refused = run(&roots, "skills install", &["--all"])
            .err()
            .expect("asks");
        assert_eq!(refused.code, "confirmation_required");
        assert!(refused.message.contains("orchestration/SKILL.md"));
        assert!(!other.exists(), "nothing was written");
        run(&roots, "skills install", &["--all", "--dry-run"]).expect("plan");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), "mine");
        let forced = run(&roots, "skills install", &["--all", "--force"]).expect("forced");
        let kept = forced.result["backups"][0].as_str().expect("kept");
        assert!(forced.text.contains(&format!("Old copy moved to: {kept}")));
        let kept = Path::new(kept);
        assert_eq!(kept.parent(), Some(backups(&roots).as_path()));
        let old = std::fs::read_to_string(kept.join("SKILL.md")).expect("backup");
        assert_eq!(old, "mine");
        assert_eq!(
            std::fs::read_to_string(&file).expect("read"),
            BUNDLED[1].installed
        );
    }

    #[test]
    fn a_skill_is_linked_into_the_folders_of_the_agents_that_are_here() {
        let root = std::env::temp_dir().join(format!("orcxide-skilllink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".cursor")).expect("directory");
        let source = |agent: &'static str, folder: &str| orcxide_core::SkillSource {
            label: agent.to_owned(),
            path: root.join(folder),
            kind: orcxide_core::SourceKind::Home,
            reader: Reader::Shared,
            agent,
        };
        let roots = SkillRoots {
            claude: root.join("claude"),
            codex: root.join("codex"),
            shared: root.join("shared"),
            others: vec![
                source("cursor", ".cursor/skills"),
                source("kiro", ".kiro/skills"),
                source("gemini", ".gemini/skills"),
            ],
        };
        let wanted: Vec<&Bundled> = BUNDLED.iter().take(1).collect();
        let places = plan(&wanted, std::slice::from_ref(&roots.shared));
        for place in &places {
            write(place, &backups(&roots)).expect("written");
        }
        link(&roots, &places).expect("linked");
        link(&roots, &places).expect("again");
        let name = wanted[0].name;
        assert!(
            root.join(".cursor/skills")
                .join(name)
                .join("SKILL.md")
                .is_file()
        );
        assert!(!root.join(".kiro").exists() && !root.join(".gemini").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
