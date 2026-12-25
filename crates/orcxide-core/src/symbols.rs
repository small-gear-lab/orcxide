//! The symbols that a workspace declares, for finding one by name without a language server.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 482c3f763:
//!   src/renderer/src/lib/editor/navigation/workspace-symbol-resolver.ts
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
//! The scores and the order are Orca's. It finds the declarations with tree-sitter; here they are found line by line.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::files_apart;

/// The most symbols that are answered.
const MOST: usize = 50;
/// A larger file is generated more often than written.
const LARGEST: u64 = 1024 * 1024;
const EXTENSIONS: &[&str] = &[
    "c", "cc", "cjs", "cpp", "cs", "cts", "go", "h", "hpp", "java", "js", "jsx", "kt", "lua",
    "mjs", "mts", "php", "py", "rb", "rs", "scala", "sh", "swift", "ts", "tsx", "zig",
];

/// A declaration by its keyword, a Go method with its receiver, or a method of a class by its brace.
static DECLARED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(function|class|interface|type|enum|const|let|var|def|func|fn|struct|trait|mod|module|namespace|record|typedef)",
        r"\b\*?\s+(?:\([^)]*\)\s*)?([A-Za-z_$][\w$]*)",
        r"|^\s+(?:(?:public|private|protected|static|async|get|set|override)\s+)*",
        r"(?!(?:if|for|while|switch|catch|return|function)\b)([A-Za-z_$][\w$]*)\s*\([^()]*\)\s*(?::[^={]*)?\{\s*$",
    ))
    .ok()
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    /// The keyword that declared it; `method` when none did.
    pub kind: String,
    pub path: PathBuf,
    /// Relative to the workspace.
    pub relative: String,
    /// Both counted from 1, the column in characters.
    pub line: u32,
    pub column: u32,
}

/// How closely a name matches: 0 for not at all, higher for better.
fn score(name: &str, query: &str) -> usize {
    if name == query {
        return 1000;
    }
    let (lower, wanted) = (name.to_lowercase(), query.to_lowercase());
    let longer = name.len().saturating_sub(query.len()).min(200);
    if lower == wanted {
        900
    } else if name.starts_with(query) {
        800 - longer
    } else if lower.starts_with(&wanted) {
        700 - longer
    } else if let Some(at) = lower.find(&wanted) {
        let before = name.get(..at).and_then(|text| text.chars().last());
        let here = name.get(at..).and_then(|text| text.chars().next());
        let boundary = matches!(before, Some('_' | '-'))
            || before.is_some_and(|c| c.is_ascii_lowercase())
                && here.is_some_and(|c| c.is_ascii_uppercase());
        let from = if boundary { 550 } else { 400 };
        from - (at * 3 + name.len()).min(150)
    } else {
        0
    }
}

fn of_tests(relative: &str) -> bool {
    let mut parts: Vec<&str> = relative.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    // `a.test.ts`, `a.spec.js`.
    let named = name
        .rsplit('.')
        .nth(1)
        .is_some_and(|middle| middle == "test" || middle == "spec");
    named
        || parts.iter().any(|part| {
            matches!(
                *part,
                "__tests__"
                    | "__mocks__"
                    | "test"
                    | "tests"
                    | "spec"
                    | "specs"
                    | "fixtures"
                    | "mocks"
            )
        })
}

/// The symbols of the files of `root` that `query`, of 2 characters at least, names; the best first.
#[must_use]
pub fn symbols(root: &Path, query: &str) -> Vec<Symbol> {
    let query = query.trim();
    let Some(declared) = DECLARED.as_ref().filter(|_| query.chars().count() >= 2) else {
        return Vec::new();
    };
    let wanted = query.to_lowercase();
    let mut found: Vec<(usize, Symbol)> = Vec::new();
    for relative in files_apart(root).0 {
        let path = root.join(&relative);
        let code = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSIONS.contains(&e));
        if !code || !fs::metadata(&path).is_ok_and(|file| file.len() <= LARGEST) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if !text.to_lowercase().contains(&wanted) {
            continue;
        }
        // What tests declare comes after what they test.
        let penalty = if of_tests(&relative) { 40 } else { 0 };
        for (at, line) in text.lines().enumerate() {
            let Ok(Some(matched)) = declared.captures(line) else {
                continue;
            };
            let Some(name) = matched.get(2).or_else(|| matched.get(3)) else {
                continue;
            };
            let score = score(name.as_str(), query);
            if score == 0 {
                continue;
            }
            let symbol = Symbol {
                name: name.as_str().to_owned(),
                kind: matched
                    .get(1)
                    .map_or("method", |keyword| keyword.as_str())
                    .to_owned(),
                path: path.clone(),
                relative: relative.clone(),
                line: u32::try_from(at + 1).unwrap_or(u32::MAX),
                column: u32::try_from(line[..name.start()].chars().count() + 1).unwrap_or(u32::MAX),
            };
            found.push((score.saturating_sub(penalty), symbol));
        }
    }
    found.sort_by(|(a, x), (b, y)| {
        b.cmp(a)
            .then_with(|| x.relative.cmp(&y.relative))
            .then_with(|| x.line.cmp(&y.line))
    });
    found.truncate(MOST);
    found.into_iter().map(|(_, symbol)| symbol).collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::symbols;

    #[test]
    fn declarations_are_found_by_name_the_closest_first() {
        let root = std::env::temp_dir().join(format!("orcxide-symbols-{}", std::process::id()));
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::write(
            root.join("a.rs"),
            "struct Widget;\nfn make_widget() {}\n// widget here\n",
        )
        .unwrap();
        fs::write(
            root.join("b.ts"),
            "class Box {\n    async widget(n: number): Promise<void> {\n",
        )
        .unwrap();
        fs::write(root.join("c.go"), "func (s *Store) WidgetCount() int {\n").unwrap();
        fs::write(
            root.join("tests/t.py"),
            "def widget():\n    if widget(x) {\n",
        )
        .unwrap();
        fs::write(root.join("note.md"), "class Widget\n").unwrap();
        let found: Vec<(String, String, u32, u32)> = symbols(&root, "widget")
            .into_iter()
            .map(|s| (s.name, s.kind, s.line, s.column))
            .collect();
        let row =
            |name: &str, kind: &str, line, column| (name.to_owned(), kind.to_owned(), line, column);
        assert_eq!(
            found,
            [
                row("widget", "method", 2, 11),
                row("widget", "def", 1, 5),
                row("Widget", "struct", 1, 8),
                row("WidgetCount", "func", 1, 17),
                row("make_widget", "fn", 2, 4),
            ]
        );
        assert_eq!(symbols(&root, "w").len(), 0);
        fs::remove_dir_all(&root).unwrap();
    }
}
