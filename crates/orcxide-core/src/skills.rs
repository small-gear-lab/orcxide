// Which directories are looked in, how deep, and that one file reached twice is one skill, follow Orca
// (https://github.com/stablyai/orca), commit a89d54042:
//   src/main/skills/discovery/skill-discovery-sources.ts
//   src/main/skills/discovery/skill-root-file-walk.ts
//   src/main/skills/discovery/skill-native-discovery.ts
//   src/main/skills/providers/skill-provider-runtime-roots.ts
//   src/shared/skills/discovery/skill-discovery-depth.ts
//   src/shared/skills/installation/skill-install-providers.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The skills of the agents: directories that hold a `SKILL.md`, in the places the agents read them from.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::plugin_skills;
use crate::sessions::Roots;

/// Who reads a skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reader {
    Claude,
    Codex,
    /// `.agents/skills`, which Codex and other agents read.
    Shared,
}

impl Reader {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::Shared];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Shared => "shared",
        }
    }

    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.name() == name)
    }

    #[must_use]
    pub const fn in_a_project(self) -> &'static str {
        match self {
            Self::Claude => ".claude/skills",
            Self::Codex => ".codex/skills",
            Self::Shared => ".agents/skills",
        }
    }
}

/// Where a skill comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceKind {
    Home,
    Repo,
    Bundled,
    Plugin,
}

/// The owner of the folders that every agent reads.
pub const SHARED_OWNER: &str = "shared";

/// A directory that skills are looked for in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSource {
    pub label: String,
    pub path: PathBuf,
    pub kind: SourceKind,
    pub reader: Reader,
    /// The agent whose folder it is, or [`SHARED_OWNER`].
    pub agent: &'static str,
}

impl SkillSource {
    pub(crate) fn new(
        label: impl Into<String>,
        path: PathBuf,
        kind: SourceKind,
        agent: &'static str,
    ) -> Self {
        let reader = match agent {
            "claude" => Reader::Claude,
            "codex" => Reader::Codex,
            _ => Reader::Shared,
        };
        Self {
            label: label.into(),
            path,
            kind,
            reader,
            agent,
        }
    }
}

/// An absolute directory that a variable names, unless it holds the home of the user, so that no unrelated
/// folders are read.
fn moved(variable: &str, home: &Path) -> Option<PathBuf> {
    let directory = PathBuf::from(std::env::var_os(variable)?);
    (directory.is_absolute() && !home.starts_with(&directory)).then_some(directory)
}

/// The folders of the home directory besides the three that skills are installed into.
fn other_sources(home: &Path) -> Vec<SkillSource> {
    use SourceKind::{Bundled, Home, Plugin};
    let at = |segments: &str| home.join(segments);
    let under = |variable: &str, rest: &str, usual: &str| {
        moved(variable, home).map_or_else(|| at(usual), |directory| directory.join(rest))
    };
    let config = moved("XDG_CONFIG_HOME", home).unwrap_or_else(|| at(".config"));
    let mut sources = vec![SkillSource::new(
        "Codex plugin cache",
        at(".codex/plugins/cache"),
        Plugin,
        "codex",
    )];
    let folders: [(&str, &str, PathBuf); 24] = [
        ("Cursor home", "cursor", at(".cursor/skills")),
        ("Continue home", "continue", at(".continue/skills")),
        ("Trae home", "trae", at(".trae-cn/skills")),
        (
            "Grok home",
            "grok",
            under("GROK_HOME", "skills", ".grok/skills"),
        ),
        ("Augment home", "aug", at(".augment/skills")),
        ("ZCode home", "zcode", at(".zcode/skills")),
        (
            "CodeBuddy home",
            "codebuddy",
            under("CODEBUDDY_CONFIG_DIR", "skills", ".codebuddy/skills"),
        ),
        (
            "Kiro home",
            "kiro",
            under("KIRO_HOME", "skills", ".kiro/skills"),
        ),
        (
            "Antigravity home",
            "antigravity",
            at(".gemini/config/skills"),
        ),
        (
            "OpenClaude home",
            "openclaude",
            under("OPENCLAUDE_CONFIG_DIR", "skills", ".openclaude/skills"),
        ),
        ("Gemini CLI home", "gemini", at(".gemini/skills")),
        (
            "Droid home",
            "droid",
            under(
                "FACTORY_HOME_OVERRIDE",
                ".factory/skills",
                ".factory/skills",
            ),
        ),
        (
            "Pi home",
            "pi",
            under("PI_CODING_AGENT_DIR", "skills", ".pi/agent/skills"),
        ),
        ("OMP home", "omp", at(".omp/agent/skills")),
        ("Qoder home", "qoder", at(".qoder/skills")),
        ("Prime Agent home", "prime-agent", at(".prime/agent/skills")),
        (
            "Copilot home",
            "copilot",
            under("COPILOT_HOME", "skills", ".copilot/skills"),
        ),
        (
            "DSH home",
            "dsh",
            under("DSH_HOME", "skills", ".dsh/skills"),
        ),
        ("Qwen Code home", "qwen-code", at(".qwen/skills")),
        ("Muse home", "muse", config.join("muse/skills")),
        ("OpenCode home", "opencode", config.join("opencode/skills")),
        (
            "Hermes home",
            "hermes",
            under("HERMES_HOME", "skills", ".hermes/skills"),
        ),
        ("Cursor", "cursor", at(".cursor/skills-cursor")),
        (
            "Antigravity CLI home",
            "antigravity",
            at(".gemini/antigravity-cli/skills"),
        ),
    ];
    sources.extend(folders.map(|(label, agent, path)| {
        // Cursor writes its own skills there.
        let kind = if label == "Cursor" { Bundled } else { Home };
        SkillSource::new(label, path, kind, agent)
    }));
    sources
}

/// The folders of a repository that agents read skills from, besides `.claude` and `.agents`.
const PROJECT_FOLDERS: [(&str, &str); 17] = [
    (".codex", "codex"),
    (".continue", "continue"),
    (".trae", "trae"),
    (".grok", "grok"),
    (".augment", "aug"),
    (".codebuddy", "codebuddy"),
    (".kiro", "kiro"),
    (".openclaude", "openclaude"),
    (".cursor", "cursor"),
    (".factory", "droid"),
    (".github", "copilot"),
    (".qoder", "qoder"),
    (".opencode", "opencode"),
    (".prime/agent", "prime-agent"),
    (".pi", "pi"),
    (".omp", "omp"),
    (".dsh", "dsh"),
];

/// Every directory that skills are looked for in: those of the user, then those of the repository at `project`.
#[must_use]
pub fn sources(roots: &SkillRoots, project: Option<&Path>) -> Vec<SkillSource> {
    let home = SourceKind::Home;
    let mut all = vec![
        SkillSource::new("Claude Code home", roots.claude.clone(), home, "claude"),
        SkillSource::new("Codex home", roots.codex.clone(), home, "codex"),
        SkillSource::new(
            "Agent skills home",
            roots.shared.clone(),
            home,
            SHARED_OWNER,
        ),
    ];
    all.extend(roots.others.iter().cloned());
    // Claude Code's configuration holds its own skills, and the home directory `.agents/skills`.
    let claude_config = roots.claude.parent();
    let home = roots.shared.parent().and_then(Path::parent);
    if let Some((claude_config, home)) = claude_config.zip(home) {
        all.extend(plugin_skills::sources(claude_config, home, project));
    }
    let Some(project) = project else {
        return all;
    };
    let name = project.file_name().unwrap_or(project.as_os_str());
    let label = format!("Repo {}", name.to_string_lossy());
    let folders = [(".agents", SHARED_OWNER), (".claude", "claude")];
    for (folder, agent) in folders.into_iter().chain(PROJECT_FOLDERS) {
        let path = project.join(folder).join("skills");
        // The home directory can be the repository.
        if all.iter().all(|source| source.path != path) {
            all.push(SkillSource::new(
                format!("{label} {folder}"),
                path,
                SourceKind::Repo,
                agent,
            ));
        }
    }
    all
}

/// Where the skills of the user are.
#[derive(Debug, Clone)]
pub struct SkillRoots {
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub shared: PathBuf,
    /// Folders that skills are read from and never installed into.
    pub others: Vec<SkillSource>,
}

impl SkillRoots {
    #[must_use]
    pub fn of_user() -> Option<Self> {
        let roots = Roots::of_user()?;
        let home = PathBuf::from(std::env::var_os("HOME")?);
        Some(Self {
            claude: roots.claude.join("skills"),
            codex: roots.codex.join("skills"),
            shared: home.join(Reader::Shared.in_a_project()),
            others: other_sources(&home),
        })
    }

    #[must_use]
    pub fn of(&self, reader: Reader) -> &Path {
        match reader {
            Reader::Claude => &self.claude,
            Reader::Codex => &self.codex,
            Reader::Shared => &self.shared,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// The directory that holds `SKILL.md`.
    pub path: PathBuf,
    pub reader: Reader,
    /// It belongs to the repository that is looked at, not to the user.
    pub of_project: bool,
    pub kind: SourceKind,
    /// The name of the folder it was found in.
    pub source: String,
    /// The agents in whose folders it is, or [`SHARED_OWNER`].
    pub agents: Vec<&'static str>,
    /// The other directories that lead to the same `SKILL.md`.
    pub linked: Vec<PathBuf>,
}

impl Skill {
    /// Whether it is one of the user's own, which orcxide may delete: not of a repository, a plugin or an agent.
    #[must_use]
    pub fn deletable(&self) -> bool {
        self.kind == SourceKind::Home
    }
}

/// The `name` and `description` that stand before the text of a `SKILL.md`.
#[must_use]
pub fn front_matter(text: &str) -> (Option<String>, String) {
    let mut name = None;
    let mut description = String::new();
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return (name, description);
    }
    let mut folded = false;
    for line in lines.take_while(|line| *line != "---") {
        if folded && line.starts_with(' ') {
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str(line.trim());
            continue;
        }
        folded = false;
        if let Some((key, value)) = line.split_once(':') {
            let value = value.trim().trim_matches(['"', '\'']);
            match key {
                "name" => name = Some(value.to_owned()),
                // `>` and `|` say that the text follows, indented.
                "description" if value.starts_with(['>', '|']) => folded = true,
                "description" => value.clone_into(&mut description),
                _ => {}
            }
        }
    }
    (name, description)
}

pub fn read(directory: &Path, reader: Reader, of_project: bool, found: &mut Vec<Skill>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(text) = fs::read_to_string(path.join("SKILL.md")) else {
            continue;
        };
        let (name, description) = front_matter(&text);
        found.push(Skill {
            name: name.unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned()),
            description,
            kind: if of_project {
                SourceKind::Repo
            } else {
                SourceKind::Home
            },
            source: String::new(),
            agents: Vec::new(),
            linked: Vec::new(),
            path,
            reader,
            of_project,
        });
    }
}

/// How many directories deep a skill is looked for under a source.
const fn depth(kind: SourceKind) -> usize {
    match kind {
        SourceKind::Plugin => 9,
        _ => 4,
    }
}

/// The directories under `directory` that hold a `SKILL.md`. Links are followed, each directory is read once, and
/// what is inside of a skill is its own.
fn walk(directory: &Path, left: usize, seen: &mut BTreeSet<PathBuf>, found: &mut Vec<PathBuf>) {
    let Ok(real) = directory.canonicalize() else {
        return;
    };
    if !seen.insert(real) {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries {
        if path.join("SKILL.md").is_file() {
            found.push(path);
        } else if left > 0 && path.is_dir() {
            walk(&path, left - 1, seen, found);
        }
    }
}

/// The skills of the user, and those of the repository at `project`. One `SKILL.md` that is reached in several
/// ways is one skill, of the first folder that holds it.
#[must_use]
pub fn skills(roots: &SkillRoots, project: Option<&Path>) -> Vec<Skill> {
    let mut found: Vec<Skill> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    for source in sources(roots, project) {
        let mut directories = Vec::new();
        walk(
            &source.path,
            depth(source.kind),
            &mut BTreeSet::new(),
            &mut directories,
        );
        for path in directories {
            let file = path.join("SKILL.md");
            let Ok(real) = file.canonicalize() else {
                continue;
            };
            if let Some(at) = files.iter().position(|known| *known == real) {
                let skill: &mut Skill = &mut found[at];
                if !skill.agents.contains(&source.agent) {
                    skill.agents.push(source.agent);
                }
                if skill.path != path && !skill.linked.contains(&path) {
                    skill.linked.push(path);
                }
                continue;
            }
            let Ok(text) = fs::read_to_string(&file) else {
                continue;
            };
            let (name, description) = front_matter(&text);
            let folder = path.file_name().unwrap_or_default().to_string_lossy();
            // Codex keeps the skills it brings under `.system` of its home.
            let bundled = source.kind == SourceKind::Home
                && path
                    .strip_prefix(&source.path)
                    .is_ok_and(|rest| rest.starts_with(".system"));
            let (kind, label) = if bundled {
                (SourceKind::Bundled, format!("{} bundled", source.label))
            } else {
                (source.kind, source.label.clone())
            };
            files.push(real);
            found.push(Skill {
                name: name.unwrap_or_else(|| folder.into_owned()),
                description,
                path,
                reader: source.reader,
                of_project: source.kind == SourceKind::Repo,
                kind,
                source: label,
                agents: vec![source.agent],
                linked: Vec::new(),
            });
        }
    }
    found.sort_by(|a, b| {
        (a.name.to_lowercase(), &a.source, &a.path).cmp(&(
            b.name.to_lowercase(),
            &b.source,
            &b.path,
        ))
    });
    found
}

/// Copy files and directories; links are left out, so that nothing outside of the skill comes along.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &target)?;
        } else if entry.file_type()?.is_file() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Copy the skill in `source` for `reader`, and say where it is now. A skill that is there is not replaced.
///
/// # Errors
///
/// When `source` holds no `SKILL.md`, a skill of its name is there, or the files cannot be copied.
pub fn add_skill(roots: &SkillRoots, source: &Path, reader: Reader) -> io::Result<PathBuf> {
    let source = source.canonicalize()?;
    if !source.join("SKILL.md").is_file() {
        return Err(io::Error::other(crate::words::said(
            "there is no SKILL.md in this directory",
            &[],
        )));
    }
    let name = source
        .file_name()
        .ok_or_else(|| io::Error::other(crate::words::said("this directory has no name", &[])))?;
    let directory = roots.of(reader);
    let target = directory.join(name);
    if target.starts_with(&source) || target.symlink_metadata().is_ok() {
        return Err(io::Error::other(crate::words::said(
            "{} is there already",
            &[&target.display().to_string()],
        )));
    }
    fs::create_dir_all(directory)?;
    copy(&source, &target)?;
    Ok(target)
}

/// What deleting a skill takes away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deletion {
    /// The link alone; the skill stays where it leads.
    Link(PathBuf),
    /// The folder with this many files, links counted as files.
    Folder(usize),
}

fn files_under(directory: &Path) -> io::Result<usize> {
    let mut count = 0;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        count += if entry.file_type()?.is_dir() {
            files_under(&entry.path())?
        } else {
            1
        };
    }
    Ok(count)
}

/// What [`remove_skill`] would take away.
///
/// # Errors
///
/// When it cannot be looked at.
pub fn skill_deletion(skill: &Skill) -> io::Result<Deletion> {
    if skill.path.symlink_metadata()?.is_symlink() {
        fs::read_link(&skill.path).map(Deletion::Link)
    } else {
        files_under(&skill.path).map(Deletion::Folder)
    }
}

/// Delete a skill. Of a link to a skill elsewhere only the link is deleted.
///
/// # Errors
///
/// When it cannot be deleted.
pub fn remove_skill(skill: &Skill) -> io::Result<()> {
    if skill.path.symlink_metadata()?.is_symlink() {
        fs::remove_file(&skill.path)
    } else {
        fs::remove_dir_all(&skill.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_are_found_added_and_removed() {
        let root = std::env::temp_dir().join(format!("orcxide-skills-{}", std::process::id()));
        let roots = SkillRoots {
            claude: root.join("claude"),
            codex: root.join("codex"),
            shared: root.join("shared"),
            others: Vec::new(),
        };
        let source = root.join("source/review");
        fs::create_dir_all(source.join("scripts")).expect("directories");
        let text = "---\nname: review\ndescription: >\n  Look at\n  a change.\n---\nbody\n";
        fs::write(source.join("SKILL.md"), text).expect("write");
        fs::write(source.join("scripts/run.sh"), "true").expect("write");
        std::os::unix::fs::symlink("/etc/hostname", source.join("link")).expect("link");

        let added = add_skill(&roots, &source, Reader::Claude).expect("add");
        assert!(added.join("scripts/run.sh").is_file());
        assert!(added.join("link").symlink_metadata().is_err());
        assert!(add_skill(&roots, &source, Reader::Claude).is_err());
        assert!(add_skill(&roots, &root, Reader::Codex).is_err());
        fs::create_dir_all(&roots.codex).expect("directory");
        std::os::unix::fs::symlink(&source, roots.codex.join("linked")).expect("link");

        let project = root.join("project");
        fs::create_dir_all(project.join(".agents/skills/local")).expect("directories");
        fs::write(project.join(".agents/skills/local/SKILL.md"), "no front").expect("write");

        let found = skills(&roots, Some(&project));
        let names: Vec<_> = found
            .iter()
            .map(|s| (s.name.as_str(), s.reader, s.of_project))
            .collect();
        assert_eq!(
            names,
            [
                ("local", Reader::Shared, true),
                ("review", Reader::Claude, false),
                ("review", Reader::Codex, false),
            ]
        );
        assert_eq!(found[1].description, "Look at a change.");

        assert_eq!(
            skill_deletion(&found[2]).expect("a link"),
            Deletion::Link(source.clone())
        );
        assert_eq!(
            skill_deletion(&found[1]).expect("a folder"),
            Deletion::Folder(2)
        );
        remove_skill(&found[2]).expect("remove the link");
        assert!(source.join("SKILL.md").is_file());
        remove_skill(&found[1]).expect("remove");
        assert_eq!(skills(&roots, None), []);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn deep_folders_are_read_and_one_file_reached_twice_is_one_skill() {
        let root = std::env::temp_dir().join(format!("orcxide-skilldeep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |directory: &str| {
            let directory = root.join(directory);
            fs::create_dir_all(&directory).expect("directory");
            fs::write(directory.join("SKILL.md"), "no front").expect("write");
        };
        write("shared/a/one");
        write("shared/a/one/references/inner");
        write("codex/.system/brought");
        write("plugins/m/p/1/skills/plugged");
        write("repo/.github/skills/hub");
        fs::create_dir_all(root.join("claude")).expect("directory");
        std::os::unix::fs::symlink(root.join("shared/a/one"), root.join("claude/one"))
            .expect("link");
        // A link to a folder above is read once.
        std::os::unix::fs::symlink(root.join("shared"), root.join("shared/a/again")).expect("link");
        let roots = SkillRoots {
            claude: root.join("claude"),
            codex: root.join("codex"),
            shared: root.join("shared"),
            others: vec![SkillSource::new(
                "Codex plugin cache",
                root.join("plugins"),
                SourceKind::Plugin,
                "codex",
            )],
        };
        let found = skills(&roots, Some(&root.join("repo")));
        let names: Vec<_> = found.iter().map(|s| (s.name.as_str(), s.kind)).collect();
        assert_eq!(
            names,
            [
                ("brought", SourceKind::Bundled),
                ("hub", SourceKind::Repo),
                ("one", SourceKind::Home),
                ("plugged", SourceKind::Plugin),
            ]
        );
        assert_eq!(found[2].agents, ["claude", SHARED_OWNER]);
        assert_eq!(found[2].linked, [root.join("shared/a/one")]);
        assert!(!found[0].deletable() && !found[3].deletable());
        let _ = fs::remove_dir_all(&root);
    }
}
