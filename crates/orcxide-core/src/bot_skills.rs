//! The skills of one bot: its own in `skills/` of its home, and those of the projects it links.
//!
//! Ported from Orca's `src/main/bots/bot-own-skills.ts`, `bot-skill-projects.ts` and
//! `src/main/native-chat/native-chat-skill-roots.ts` at commit f1b33602821c.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::skills::{Reader, Skill, read};

/// Where a bot keeps its own skills.
pub const OWN_SKILLS: &str = "skills";
/// The folders of a home through which the agents find them.
const AGENT_FOLDERS: [&str; 2] = [".claude", ".agents"];
/// The file of a home that names the linked projects.
const PROJECTS: &str = ".orcxide/skill-projects.json";

fn sorted(mut found: Vec<Skill>) -> Vec<Skill> {
    found.sort_by(|a, b| (&a.name, &a.path).cmp(&(&b.name, &b.path)));
    found
}

/// The skills in `directory` that hold a real `SKILL.md`, which declares a name and a description. A `SKILL.md`
/// that is itself a link could be any file, so it never counts.
fn admitted(directory: &Path) -> Vec<Skill> {
    let mut found = Vec::new();
    read(directory, Reader::Claude, false, &mut found);
    found.retain(|skill| {
        let file = skill.path.join("SKILL.md").symlink_metadata();
        file.is_ok_and(|file| file.is_file()) && !skill.description.is_empty()
    });
    sorted(found)
}

/// The skills that are the bot's own: real folders right under `skills/` of its `home`, never links.
#[must_use]
pub fn own_skills(home: &Path) -> Vec<Skill> {
    let mut found = admitted(&home.join(OWN_SKILLS));
    found.retain(|skill| {
        skill
            .path
            .symlink_metadata()
            .is_ok_and(|folder| folder.is_dir())
    });
    found
}

/// The skills of the project at `path`: those in `.agents/skills`, else in `.claude/skills`.
#[must_use]
pub fn project_skills(path: &Path) -> Vec<Skill> {
    [".agents/skills", ".claude/skills"]
        .into_iter()
        .map(|folder| admitted(&path.join(folder)))
        .find(|found| !found.is_empty())
        .unwrap_or_default()
}

/// The projects the bot with this `home` links for their skills.
#[must_use]
pub fn linked_projects(home: &Path) -> Vec<PathBuf> {
    let text = fs::read_to_string(home.join(PROJECTS)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

/// The projects whose skills a bot uses: the one it is bound to, then those it links.
fn skill_projects(home: &Path, bound: Option<&Path>) -> Vec<PathBuf> {
    let mut projects = linked_projects(home);
    if let Some(bound) = bound {
        projects.retain(|one| one != bound);
        projects.insert(0, bound.to_path_buf());
    }
    projects
}

/// Link the project at `path`, or take its link away.
///
/// # Errors
///
/// When the file of the home cannot be written.
pub fn set_linked(home: &Path, path: &Path, linked: bool) -> io::Result<()> {
    let mut projects = linked_projects(home);
    projects.retain(|one| one != path);
    if linked {
        projects.push(path.to_path_buf());
    }
    let file = home.join(PROJECTS);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(file, serde_json::to_string_pretty(&projects)?)
}

/// Make a skills folder of `home` show `skills/`: as one link, so that a skill made in a chat is there at once. A
/// folder that holds skills of its own gets one link for each instead, and nothing in it is replaced.
fn link_own(home: &Path, agent: &str) -> io::Result<()> {
    let folder = home.join(agent).join(OWN_SKILLS);
    let whole = Path::new("..").join(OWN_SKILLS);
    match folder.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(home.join(agent))?;
            symlink(whole, folder)
        }
        Err(error) => Err(error),
        Ok(found) if found.is_dir() => {
            for skill in own_skills(home) {
                let Some(name) = skill.path.file_name() else {
                    continue;
                };
                let link = folder.join(name);
                if link.symlink_metadata().is_err() {
                    symlink(Path::new("../..").join(OWN_SKILLS).join(name), link)?;
                }
            }
            Ok(())
        }
        Ok(_) => Ok(()),
    }
}

/// One link name for each skill, unique across the projects.
fn link_names(skills: &[Skill]) -> BTreeMap<String, PathBuf> {
    let mut links = BTreeMap::new();
    for skill in skills {
        let base = skill.path.file_name().map_or_else(
            || "skill".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let mut link = base.clone();
        let mut n = 2;
        while links.contains_key(&link) {
            link = format!("{base}-{n}");
            n += 1;
        }
        links.insert(link, skill.path.clone());
    }
    links
}

/// Make `folder` hold exactly these links, in place; anything there that is not a link is left alone.
fn sync_links(folder: &Path, links: &BTreeMap<String, PathBuf>) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let Ok(target) = fs::read_link(entry.path()) else {
            continue;
        };
        if links.get(&*entry.file_name().to_string_lossy()) != Some(&target) {
            fs::remove_file(entry.path())?;
        }
    }
    for (name, target) in links {
        let link = folder.join(name);
        if link.symlink_metadata().is_err() {
            symlink(target, link)?;
        }
    }
    Ok(())
}

/// Bring the links up to date for a chat that starts: those of the home to its own skills, and in `linked`, a
/// folder outside of the home, those to the skills of the linked projects. That folder, when it has any.
///
/// # Errors
///
/// When a link cannot be made.
pub fn sync(home: &Path, bound: Option<&Path>, linked: &Path) -> io::Result<Option<PathBuf>> {
    if !own_skills(home).is_empty() {
        for agent in AGENT_FOLDERS {
            link_own(home, agent)?;
        }
    }
    let skills: Vec<Skill> = skill_projects(home, bound)
        .iter()
        .flat_map(|project| project_skills(project))
        .collect();
    let folder = linked.join(".claude").join(OWN_SKILLS);
    if skills.is_empty() && !folder.exists() {
        return Ok(None);
    }
    sync_links(&folder, &link_names(&skills))?;
    Ok((!skills.is_empty()).then(|| linked.to_path_buf()))
}

/// What a chat is told of the skills of the linked projects, for agents that do not load them themselves.
#[must_use]
pub fn linked_section(home: &Path, bound: Option<&Path>) -> Option<String> {
    let projects: Vec<(String, Vec<Skill>)> = skill_projects(home, bound)
        .iter()
        .map(|path| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            (name.to_string_lossy().into_owned(), project_skills(path))
        })
        .filter(|(_, skills)| !skills.is_empty())
        .collect();
    if projects.is_empty() {
        return None;
    }
    let names: Vec<&str> = projects.iter().map(|(name, _)| name.as_str()).collect();
    let mut section = format!(
        "## Skills from linked projects\n\nSkills from {}: use them to plan and drive that project's work; code work \
         still goes to a worker in that project, which has them too; name the skill in the spec. Read a skill's file \
         when it fits.\n",
        names.join(", ")
    );
    for (project, skills) in &projects {
        for skill in skills {
            // Writing to a string does not fail.
            let _ = write!(
                section,
                "\n- {project}: {} — {} ({})",
                skill.name,
                skill.description,
                skill.path.join("SKILL.md").display()
            );
        }
    }
    Some(section)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(folder: &Path, name: &str) {
        fs::create_dir_all(folder.join(name)).expect("directory");
        let text = format!("---\nname: {name}\ndescription: Does {name}.\n---\n");
        fs::write(folder.join(name).join("SKILL.md"), text).expect("write");
    }

    #[test]
    fn a_bot_sees_its_own_skills_and_those_of_the_projects_it_links() {
        let root = std::env::temp_dir().join(format!("orcxide-bot-skills-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (home, linked) = (root.join("home"), root.join("linked"));
        let (first, second) = (root.join("first"), root.join("second"));
        skill(&home.join("skills"), "triage");
        skill(&first.join(".agents/skills"), "deploy");
        skill(&second.join(".claude/skills"), "deploy");
        // One whose file is a link is not taken.
        fs::create_dir_all(first.join(".agents/skills/odd")).expect("directory");
        symlink(
            first.join(".agents/skills/deploy/SKILL.md"),
            first.join(".agents/skills/odd/SKILL.md"),
        )
        .expect("link");
        fs::create_dir_all(&home).expect("directory");
        assert_eq!(sync(&home, None, &linked).expect("synced"), None);
        set_linked(&home, &first, true).expect("linked");
        set_linked(&home, &second, true).expect("linked");

        assert_eq!(
            sync(&home, None, &linked).expect("synced"),
            Some(linked.clone())
        );
        for agent in AGENT_FOLDERS {
            assert!(home.join(agent).join("skills/triage/SKILL.md").is_file());
        }
        assert!(linked.join(".claude/skills/deploy/SKILL.md").is_file());
        assert!(linked.join(".claude/skills/deploy-2/SKILL.md").is_file());
        assert!(!linked.join(".claude/skills/odd").exists());
        let told = linked_section(&home, None).expect("section");
        assert!(told.contains("Skills from first, second:"), "{told}");
        assert!(told.contains("- second: deploy — Does deploy."), "{told}");

        set_linked(&home, &first, false).expect("unlinked");
        set_linked(&home, &second, false).expect("unlinked");
        assert_eq!(sync(&home, None, &linked).expect("synced"), None);
        assert!(!linked.join(".claude/skills/deploy").exists());
        // The skills of the projects are still theirs.
        assert!(first.join(".agents/skills/deploy/SKILL.md").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_skills_folder_with_its_own_skills_is_not_replaced() {
        let home = std::env::temp_dir().join(format!("orcxide-bot-legacy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        skill(&home.join("skills"), "triage");
        skill(&home.join(".claude/skills"), "older");
        sync(&home, None, &home.join("none")).expect("synced");
        assert!(home.join(".claude/skills/older/SKILL.md").is_file());
        assert!(home.join(".claude/skills/triage/SKILL.md").is_file());
        let _ = fs::remove_dir_all(&home);
    }
}
