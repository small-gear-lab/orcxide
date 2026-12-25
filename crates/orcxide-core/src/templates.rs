// The templates of `.orca/templates`, their names and placeholders, and the names of new files are ported from Orca
// (https://github.com/stablyai/orca), commit 482c3f76:
// src/renderer/src/lib/editor/markdown/documents/markdown-document-templates.ts,
// src/renderer/src/lib/editor/file-operations/create-untitled-markdown.ts.
// Copyright (c) 2026 Lovecast Inc., MIT license: see licenses/orca-MIT.txt.

//! New Markdown files, empty or from a template of the workspace.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use crate::doc_links::{is_document, without_extension};

/// Where the templates of a workspace are.
pub const ROOT: &str = ".orca/templates";
const DEPTH: usize = 8;
const COUNT: usize = 100;
/// How many names are tried for a new file.
const NAMES: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub name: String,
    /// From the directory of the templates.
    pub path: String,
}

/// `getting-started.md` as `Getting started`.
fn title(file: &str) -> String {
    let words = without_extension(file).replace(['-', '_'], " ");
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut letters = words.chars();
    letters.next().map_or_else(
        || "Untitled".to_owned(),
        |first| first.to_uppercase().chain(letters).collect(),
    )
}

fn collect(directory: &Path, relative: &str, depth: usize, into: &mut Vec<Template>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        if into.len() >= COUNT {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        // A link is not followed: it may lead anywhere.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = format!("{relative}{name}");
        if kind.is_dir() && depth < DEPTH && name != ".git" && name != "node_modules" {
            collect(&entry.path(), &format!("{path}/"), depth + 1, into);
        } else if kind.is_file() && is_document(&name) {
            into.push(Template {
                name: title(&name),
                path,
            });
        }
    }
}

/// The templates of the workspace at `root`, by name.
#[must_use]
pub fn templates(root: &Path) -> Vec<Template> {
    let directory = root.join(ROOT);
    let mut found = Vec::new();
    // Nor is the way to them.
    let inside = |directory: PathBuf| {
        let top = root.canonicalize().ok()?;
        directory
            .canonicalize()
            .ok()?
            .starts_with(top)
            .then_some(())
    };
    if inside(directory.clone()).is_some() {
        collect(&directory, "", 0, &mut found);
    }
    found.sort_by_cached_key(|template| (template.name.to_lowercase(), template.path.clone()));
    found
}

/// `{{title}}`, `{{filename}}`, `{{date}}`, `{{time}}` and `{{datetime}}` filled in; other names stay.
fn filled(text: &str, file: &str, date: &str, time: &str) -> String {
    let mut filled = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let (before, from) = rest.split_at(start);
        filled.push_str(before);
        let value = from[2..].find("}}").and_then(|end| {
            let value = match from[2..2 + end].trim() {
                "title" => title(file),
                "filename" => file.to_owned(),
                "date" => date.to_owned(),
                "time" => time.to_owned(),
                "datetime" => format!("{date} {time}"),
                _ => return None,
            };
            Some((value, end + 4))
        });
        if let Some((value, length)) = value {
            filled.push_str(&value);
            rest = &from[length..];
        } else {
            filled.push('{');
            rest = &from[1..];
        }
    }
    filled.push_str(rest);
    filled
}

/// Make `untitled.md`, or the next name that is free, in `directory`, holding what `template` of the workspace at
/// `root` says. Nothing that is there is written over.
///
/// # Errors
///
/// When the template cannot be read or the file cannot be written.
pub fn new_markdown(
    root: &Path,
    directory: &Path,
    template: Option<&Template>,
) -> io::Result<PathBuf> {
    let text = template
        .map(|template| fs::read_to_string(root.join(ROOT).join(&template.path)))
        .transpose()?;
    let now = jiff::ZonedDateTime::now();
    let (date, time) = (
        now.strftime("%Y-%m-%d").to_string(),
        now.strftime("%H:%M").to_string(),
    );
    for attempt in 1..=NAMES {
        let name = if attempt == 1 {
            "untitled.md".to_owned()
        } else {
            format!("untitled-{attempt}.md")
        };
        let path = directory.join(&name);
        match fs::File::create_new(&path) {
            Ok(mut file) => {
                if let Some(text) = &text {
                    file.write_all(filled(text, &name, &date, &time).as_bytes())?;
                }
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

/// Make `untitled<extension>` in `directory`, holding `content`, under the first name that is free. Nothing that
/// is there is written over.
///
/// # Errors
///
/// When the file cannot be written.
pub fn new_untitled(directory: &Path, extension: &str, content: &str) -> io::Result<PathBuf> {
    for attempt in 1..=NAMES {
        let name = if attempt == 1 {
            format!("untitled{extension}")
        } else {
            format!("untitled-{attempt}{extension}")
        };
        let path = directory.join(name);
        match fs::File::create_new(&path) {
            Ok(mut file) => {
                file.write_all(content.as_bytes())?;
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Template, filled, new_markdown, templates};

    #[test]
    fn templates_are_listed_filled_in_and_nothing_is_written_over() {
        let root =
            std::env::temp_dir().join(format!("orcxide-md-templates-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let at = root.join(".orca/templates/team");
        fs::create_dir_all(&at).expect("directory");
        fs::write(
            at.join("weekly-note.md"),
            "# {{ title }} {{filename}} {{other}}\n",
        )
        .expect("write");
        fs::write(at.join("skip.txt"), "no").expect("write");
        let found = templates(&root);
        let weekly = Template {
            name: "Weekly note".to_owned(),
            path: "team/weekly-note.md".to_owned(),
        };
        assert_eq!(found, [weekly]);
        fs::write(root.join("untitled.md"), "mine").expect("write");
        let new = new_markdown(&root, &root, found.first()).expect("new");
        assert_eq!(new, root.join("untitled-2.md"));
        assert_eq!(
            fs::read_to_string(new).expect("read"),
            "# Untitled 2 untitled-2.md {{other}}\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("untitled.md")).expect("read"),
            "mine"
        );
        assert_eq!(filled("{{date}} {{ {{time}}", "a.md", "d", "t"), "d {{ t");
        let _ = fs::remove_dir_all(&root);
    }
}
