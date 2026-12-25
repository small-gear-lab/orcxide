// The `[[target|alias]]` links between documents and what they resolve to are ported from Orca
// (https://github.com/stablyai/orca), commit 482c3f76:
// src/renderer/src/components/editor/markdown/documents/markdown-doc-links.ts.
// Copyright (c) 2026 Lovecast Inc., MIT license: see licenses/orca-MIT.txt.

//! Links from one Markdown document of a workspace to another, written `[[name]]`.

/// A link as it is written between the brackets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocLink<'a> {
    pub target: &'a str,
    /// What is shown: the alias, or the target without one.
    pub label: &'a str,
}

/// What a target names among the documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Found {
        path: String,
        heading: Option<String>,
    },
    Missing,
    Ambiguous(Vec<String>),
}

/// The link whose brackets hold `raw`, when that is one.
#[must_use]
pub fn parse(raw: &str) -> Option<DocLink<'_>> {
    if raw.contains(['[', ']', '\r', '\n']) {
        return None;
    }
    let (target, alias) = match raw.split_once('|') {
        Some((target, alias)) => (target.trim(), Some(alias.trim())),
        None => (raw.trim(), None),
    };
    if target.is_empty() || alias == Some("") {
        return None;
    }
    Some(DocLink {
        target,
        label: alias.unwrap_or(target),
    })
}

/// A path without the extension of a Markdown file.
#[must_use]
pub fn without_extension(path: &str) -> &str {
    for extension in [".markdown", ".mdx", ".md"] {
        let at = path.len().saturating_sub(extension.len());
        if path
            .get(at..)
            .is_some_and(|end| end.eq_ignore_ascii_case(extension))
        {
            return &path[..at];
        }
    }
    path
}

/// Whether a path is of a document that can be linked to.
#[must_use]
pub fn is_document(path: &str) -> bool {
    without_extension(path).len() < path.len()
}

fn key(value: &str) -> String {
    let mut key = value.trim().to_lowercase();
    while let Some(rest) = key.strip_prefix("./") {
        key = rest.to_owned();
    }
    key
}

/// The documents whose path, path without extension or name is `target`, the first of these that has any.
fn matching<'a>(target: &str, documents: &'a [String]) -> Vec<&'a String> {
    let wanted = key(target);
    let short = without_extension(&wanted);
    let exact: Vec<_> = documents
        .iter()
        .filter(|path| key(path) == wanted)
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    let relative: Vec<_> = documents
        .iter()
        .filter(|path| key(without_extension(path)) == short)
        .collect();
    if !relative.is_empty() || wanted.contains('/') {
        return relative;
    }
    documents
        .iter()
        .filter(|path| {
            let name = path.rsplit('/').next().unwrap_or(path);
            key(without_extension(name)) == short
        })
        .collect()
}

/// Find the document of `target` among `documents`, which are paths from the top of the workspace.
#[must_use]
pub fn resolve(target: &str, documents: &[String]) -> Resolution {
    let (document, heading) = match target.split_once('#') {
        // A file may have `#` in its name: the whole target is that path then.
        Some(_) if documents.iter().any(|path| key(path) == key(target)) => (target, None),
        Some((document, heading)) if !document.is_empty() => (document, Some(heading.trim())),
        _ => (target, None),
    };
    match matching(document, documents).as_slice() {
        [] => Resolution::Missing,
        [path] => Resolution::Found {
            path: (*path).clone(),
            heading: heading.filter(|h| !h.is_empty()).map(str::to_owned),
        },
        many => Resolution::Ambiguous(many.iter().map(|path| (*path).clone()).collect()),
    }
}

/// What completion writes for a document: its name when that names it alone, its path otherwise.
#[must_use]
pub fn completion(path: &str, documents: &[String]) -> String {
    let name = without_extension(path.rsplit('/').next().unwrap_or(path));
    let alone =
        matches!(resolve(name, documents), Resolution::Found { path: found, .. } if found == path);
    if alone && !name.contains(['#', '|', '[', ']']) {
        name.to_owned()
    } else if path.contains('#') {
        path.to_owned()
    } else {
        without_extension(path).to_owned()
    }
}

/// The anchor of a heading, as GitHub makes it.
#[must_use]
pub fn anchor(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c => c.is_alphanumeric().then_some(c),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Resolution, anchor, completion, parse, resolve};

    fn found(path: &str, heading: Option<&str>) -> Resolution {
        Resolution::Found {
            path: path.to_owned(),
            heading: heading.map(str::to_owned),
        }
    }

    #[test]
    fn links_are_read_and_resolved() {
        let link = parse(" Guide | the guide ").expect("link");
        assert_eq!((link.target, link.label), ("Guide", "the guide"));
        assert_eq!((parse("a|"), parse(" "), parse("a[b")), (None, None, None));
        let documents: Vec<String> = ["docs/Guide.md", "docs/a/note.md", "b/note.md", "c#.md"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(resolve("guide", &documents), found("docs/Guide.md", None));
        assert_eq!(
            resolve("docs/guide#Two words", &documents),
            found("docs/Guide.md", Some("Two words"))
        );
        assert_eq!(resolve("c#.md", &documents), found("c#.md", None));
        assert!(
            matches!(resolve("note", &documents), Resolution::Ambiguous(many) if many.len() == 2)
        );
        assert_eq!(resolve("x/guide", &documents), Resolution::Missing);
        assert_eq!(completion("docs/Guide.md", &documents), "Guide");
        assert_eq!(completion("b/note.md", &documents), "b/note");
        assert_eq!(anchor("Two words, & more!"), "two-words--more");
    }
}
