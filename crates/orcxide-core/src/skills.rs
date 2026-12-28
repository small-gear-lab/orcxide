//! The skills of the agents: directories that hold a `SKILL.md`, in the places the agents read them from.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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

/// Where the skills of the user are.
#[derive(Debug, Clone)]
pub struct SkillRoots {
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub shared: PathBuf,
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
            path,
            reader,
            of_project,
        });
    }
}

/// The skills of the user, and those of the repository at `project`.
#[must_use]
pub fn skills(roots: &SkillRoots, project: Option<&Path>) -> Vec<Skill> {
    let mut found = Vec::new();
    for reader in Reader::ALL {
        read(roots.of(reader), reader, false, &mut found);
        if let Some(project) = project {
            let directory = project.join(reader.in_a_project());
            // The home directory can be the repository.
            if directory != roots.of(reader) {
                read(&directory, reader, true, &mut found);
            }
        }
    }
    found.sort_by(|a, b| (&a.name, a.reader, a.of_project).cmp(&(&b.name, b.reader, b.of_project)));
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
}
