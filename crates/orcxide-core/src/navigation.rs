// Where a name is declared, followed through imports, where it is used and how it is called, without a language
// server. The order of the search, the patterns of declarations and imports, and the ranking of files follow Orca
// (https://github.com/stablyai/orca), commit 2d3012bf3:
//   src/renderer/src/lib/editor/navigation/symbol-definition-resolver.ts
//   src/renderer/src/lib/editor/navigation/symbol-references-resolver.ts
//   src/renderer/src/lib/editor/navigation/definition-candidate-ranking.ts
//   src/renderer/src/lib/editor/navigation/import-path-resolver.ts
//   src/renderer/src/lib/editor/navigation/import-candidate-paths.ts
//   src/renderer/src/lib/editor/navigation/direct-import-definition-resolver.ts
//   src/renderer/src/lib/editor/navigation/barrel-reexport-resolver.ts
//   src/renderer/src/lib/editor/navigation/tsconfig-paths-resolver.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
// Orca reads the syntax with tree-sitter; here the lines are looked at as text.

//! Going through code by its text: definitions, imports, uses and signatures.

use std::fs;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use fancy_regex::Regex;

use crate::files_apart;

/// A larger file is generated more often than written.
const LARGEST: u64 = 1024 * 1024;
/// The most files that are read for declarations, and for uses.
const DECLARING_FILES: usize = 24;
const USING_FILES: usize = 30;
/// The most uses that are answered.
const MOST: usize = 500;
/// How many re-exports are followed.
const HOPS: usize = 4;

/// A place in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    /// Both counted from 1, the column in characters.
    pub line: u32,
    pub column: u32,
    /// Of the name there, in characters; 0 for the start of a whole file.
    pub length: u32,
}

/// How a function is declared, and which of its parameters is being written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub label: String,
    /// The bytes of each parameter in the label.
    pub parameters: Vec<Range<usize>>,
    pub active: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Ecmascript,
    Python,
    Rust,
    Go,
    Java,
    Cpp,
    CSharp,
    Ruby,
    Php,
    Shell,
    Other,
}

impl Family {
    fn of(path: &Path) -> Self {
        let kind = path
            .extension()
            .map_or_default(|kind| kind.to_string_lossy().to_ascii_lowercase());
        match kind.as_str() {
            "ts" | "tsx" | "cts" | "mts" | "js" | "jsx" | "cjs" | "mjs" => Self::Ecmascript,
            "py" | "pyi" => Self::Python,
            "rs" => Self::Rust,
            "go" => Self::Go,
            "java" => Self::Java,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => Self::Cpp,
            "cs" => Self::CSharp,
            "rb" => Self::Ruby,
            "php" => Self::Php,
            "sh" | "bash" => Self::Shell,
            _ => Self::Other,
        }
    }

    const fn hash_comments(self) -> bool {
        matches!(self, Self::Python | Self::Ruby | Self::Shell | Self::Other)
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The name around the byte `offset`.
#[must_use]
pub fn name_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let offset = offset.min(text.len());
    if !text.is_char_boundary(offset) {
        return None;
    }
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(offset, |(at, _)| at);
    let end = text[offset..]
        .find(|c| !is_word(c))
        .map_or(text.len(), |at| offset + at);
    let found = start..end;
    let first = text[found.clone()].chars().next()?;
    (!first.is_numeric()).then_some(found)
}

/// The line of `offset`, as its number from 0, where it starts and its text.
fn line_at(text: &str, offset: usize) -> (usize, usize, &str) {
    let offset = offset.min(text.len());
    let start = text[..offset].rfind('\n').map_or(0, |at| at + 1);
    let end = text[start..].find('\n').map_or(text.len(), |at| start + at);
    (
        text[..start].matches('\n').count(),
        start,
        &text[start..end],
    )
}

fn number(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn place(path: &Path, line: usize, text: &str, name: Range<usize>) -> Location {
    Location {
        path: path.to_path_buf(),
        line: number(line + 1),
        column: number(text[..name.start].chars().count() + 1),
        length: number(text[name].chars().count()),
    }
}

const fn start_of(path: PathBuf) -> Location {
    Location {
        path,
        line: 1,
        column: 1,
        length: 0,
    }
}

/// The text with its comments and the insides of its strings blanked, line by line, so that what only looks like
/// code is not taken for it. The lengths stay.
fn code_of(text: &str, family: Family) -> String {
    let mut out = String::with_capacity(text.len());
    let mut block = false;
    let mut quote: Option<char> = None;
    let mut chars = text.chars().peekable();
    let blank = |out: &mut String, c: char| {
        if c == '\n' {
            out.push('\n');
        } else {
            (0..c.len_utf8()).for_each(|_| out.push(' '));
        }
    };
    let mut line_comment = false;
    let mut before = ' ';
    while let Some(c) = chars.next() {
        if c == '\n' {
            line_comment = false;
            // Only a template runs over lines.
            if quote != Some('`') {
                quote = None;
            }
            out.push('\n');
        } else if line_comment {
            blank(&mut out, c);
        } else if block {
            blank(&mut out, c);
            if before == '*' && c == '/' {
                block = false;
            }
        } else if let Some(open) = quote {
            if c == '\\' {
                blank(&mut out, c);
                if let Some(next) = chars.next() {
                    blank(&mut out, next);
                }
            } else if c == open {
                quote = None;
                out.push(c);
            } else {
                blank(&mut out, c);
            }
        } else if if family.hash_comments() {
            c == '#'
        } else {
            c == '/' && chars.peek() == Some(&'/')
        } {
            line_comment = true;
            blank(&mut out, c);
        } else if !family.hash_comments() && c == '/' && chars.peek() == Some(&'*') {
            block = true;
            blank(&mut out, c);
            if let Some(star) = chars.next() {
                blank(&mut out, star);
            }
            before = ' ';
            continue;
        } else if matches!(c, '"' | '`') || (c == '\'' && !matches!(family, Family::Rust)) {
            quote = Some(c);
            out.push(c);
        } else {
            out.push(c);
        }
        before = c;
    }
    out
}

/// The lines that declare `name`, as Orca's pattern for them.
fn declaration(name: &str, family: Family) -> Option<Regex> {
    let name = regex_escape(name);
    let blocks = "function|class|interface|type|enum|def|func|fn|struct|trait|mod|module|namespace|record|typedef|define";
    let keyword = format!("(?:\\b(?:{blocks})|(?:^|\\S\\s+)(?:const|let|var))\\s+");
    let owner = "(?:[\\w:.]*[:.]|\\([^)\\n]{0,160}\\)\\s*)?";
    let generics = "(?:<[^()\\n]{0,160}>)?";
    let mut ways = vec![format!("{keyword}{owner}({name})(?::?$|:?[^\\w$:])")];
    if family != Family::Python {
        let modifiers = "public|private|protected|internal|static|override|virtual|abstract|async";
        ways.push(format!(
            "\\b(?:{modifiers})\\s(?:[^:;=(){{}}\\n]{{0,160}}[^\\w$.])?({name}){generics}\\s*(?:[(;=:]|\\{{\\s*(?:get|set|init)\\b)"
        ));
    }
    if family != Family::Ruby {
        let returns = "(?::(?:[^;=\\n]|=>){0,160})?";
        ways.push(format!(
            "^\\s*(?:(?:get|set)\\s+)?({name}){generics}\\s*\\([^)\\n]{{0,160}}\\)\\s*{returns}\\{{"
        ));
    }
    if family == Family::Cpp {
        ways.push(format!(
            "^\\w[^;=(){{}}\\n]{{0,160}}[^\\w$.]({name})\\s*\\([^;\\n]*$"
        ));
    }
    Regex::new(&ways.join("|")).ok()
}

fn regex_escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if !c.is_alphanumeric() && c != '_' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Where `text`, the file at `path`, declares `name`.
fn declared(path: &Path, text: &str, name: &str) -> Vec<Location> {
    let family = Family::of(path);
    let Some(pattern) = declaration(name, family) else {
        return Vec::new();
    };
    let code = code_of(text, family);
    let mut found = Vec::new();
    for (at, (line, code)) in text.split('\n').zip(code.split('\n')).enumerate() {
        if !code.contains(name) {
            continue;
        }
        let Ok(Some(matched)) = pattern.captures(code) else {
            continue;
        };
        if let Some(group) = matched.iter().skip(1).flatten().next() {
            found.push(place(path, at, line, group.range()));
        }
    }
    found
}

fn read(path: &Path) -> Option<String> {
    let found = fs::metadata(path).ok()?;
    if !found.is_file() || found.len() > LARGEST {
        return None;
    }
    fs::read_to_string(path).ok()
}

/// `path` without `.` and `..`; nothing when it leaves what it starts with.
fn flat(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            part => out.push(part),
        }
    }
    Some(out)
}

/// The first of `base` with these endings that is a file of the workspace.
fn first_file(root: &Path, base: &Path, endings: &[&str]) -> Option<PathBuf> {
    let base = flat(base)?;
    endings.iter().find_map(|ending| {
        let mut candidate = base.clone().into_os_string();
        candidate.push(ending);
        let candidate = PathBuf::from(candidate);
        (candidate.starts_with(root) && candidate.is_file()).then_some(candidate)
    })
}

const ES_ENDINGS: [&str; 15] = [
    ".ts",
    ".tsx",
    ".js",
    ".jsx",
    ".mts",
    ".cts",
    ".mjs",
    ".cjs",
    ".d.ts",
    "/index.ts",
    "/index.tsx",
    "/index.js",
    "/index.jsx",
    "/index.d.ts",
    "",
];

/// The file of a module of TypeScript or JavaScript.
fn es_file(root: &Path, base: &Path) -> Option<PathBuf> {
    let name = base.file_name()?.to_string_lossy().into_owned();
    // A written `.js` may stand for the `.ts` it is made from.
    for (written, others) in [
        (".mjs", &[".mjs", ".mts", ".d.mts"][..]),
        (".cjs", &[".cjs", ".cts", ".d.cts"]),
        (".js", &[".js", ".ts", ".tsx", ".d.ts"]),
        (".jsx", &[".jsx", ".tsx", ".ts", ".d.ts"]),
    ] {
        if let Some(stem) = name.strip_suffix(written) {
            return first_file(root, &base.with_file_name(stem), others);
        }
    }
    if name.contains('.')
        && let Some(found) = first_file(root, base, &[""])
    {
        return Some(found);
    }
    first_file(root, base, &ES_ENDINGS)
}

/// The text of JSON with comments and trailing commas as JSON.
fn plain_json(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if quoted {
            out.push(c);
            if c == '\\' {
                out.extend(chars.next());
            } else if c == '"' {
                quoted = false;
            }
        } else if c == '"' {
            quoted = true;
            out.push(c);
        } else if c == '/' && chars.peek() == Some(&'/') {
            while chars.peek().is_some_and(|&c| c != '\n') {
                chars.next();
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut before = ' ';
            for c in chars.by_ref() {
                if before == '*' && c == '/' {
                    break;
                }
                before = c;
            }
        } else {
            if matches!(c, '}' | ']') {
                let kept = out.trim_end().len();
                if out[..kept].ends_with(',') {
                    out.truncate(kept - 1);
                }
            }
            out.push(c);
        }
    }
    out
}

/// The file that an alias of `paths` of the nearest `tsconfig.json` or `jsconfig.json` stands for.
fn alias_file(root: &Path, file: &Path, specifier: &str) -> Option<PathBuf> {
    let config = file
        .ancestors()
        .skip(1)
        .take_while(|directory| directory.starts_with(root))
        .find_map(|directory| {
            ["tsconfig.json", "jsconfig.json"]
                .into_iter()
                .find_map(|name| Some((directory, read(&directory.join(name))?)))
        })?;
    let (directory, text) = config;
    let value: serde_json::Value = serde_json::from_str(&plain_json(&text)).ok()?;
    let options = value.get("compilerOptions")?;
    let base = options.get("baseUrl").and_then(|base| base.as_str());
    let from = directory.join(base.unwrap_or("."));
    for (pattern, targets) in options.get("paths")?.as_object()? {
        let matched = match pattern.split_once('*') {
            Some((start, end)) => specifier
                .strip_prefix(start)
                .and_then(|rest| rest.strip_suffix(end)),
            None => (pattern == specifier).then_some(""),
        };
        let Some(matched) = matched else {
            continue;
        };
        for target in targets.as_array()?.iter().filter_map(|t| t.as_str()) {
            if let Some(found) = es_file(root, &from.join(target.replace('*', matched))) {
                return Some(found);
            }
        }
    }
    None
}

/// The directory that `use crate::` starts at: `src` beside the nearest `Cargo.toml`.
fn crate_source(root: &Path, file: &Path) -> Option<PathBuf> {
    file.ancestors()
        .skip(1)
        .take_while(|directory| directory.starts_with(root))
        .find(|directory| directory.join("Cargo.toml").is_file())
        .map(|directory| directory.join("src"))
}

/// The directory that holds the modules that are declared in `file`.
fn modules_of(file: &Path) -> Option<PathBuf> {
    let parent = file.parent()?;
    let stem = file.file_stem()?.to_str()?;
    Some(if matches!(stem, "mod" | "lib" | "main") {
        parent.to_path_buf()
    } else {
        parent.join(stem)
    })
}

/// The file of the module that the `::`-path names, and what of the path is left inside it.
fn rust_module(root: &Path, file: &Path, path: &[&str]) -> Option<(PathBuf, usize)> {
    let (mut at, mut taken) = match *path.first()? {
        "crate" => (crate_source(root, file)?, 1),
        "self" => (modules_of(file)?, 1),
        "super" => {
            let mut at = modules_of(file)?;
            let supers = path.iter().take_while(|&&part| part == "super").count();
            for _ in 0..supers {
                at = at.parent()?.to_path_buf();
            }
            (at, supers)
        }
        _ => (modules_of(file)?, 0),
    };
    let mut found = first_file(root, &at, &[".rs", "/mod.rs", "/lib.rs", "/main.rs"]);
    while taken < path.len() {
        at.push(path[taken]);
        let Some(next) = first_file(root, &at, &[".rs", "/mod.rs"]) else {
            break;
        };
        found = Some(next);
        taken += 1;
    }
    Some((found?, taken))
}

/// The file of a module of Python: relative to the file for leading dots, else in the workspace.
fn python_file(root: &Path, file: &Path, module: &str) -> Option<PathBuf> {
    let dots = module.chars().take_while(|&c| c == '.').count();
    let rest = module[dots..].replace('.', "/");
    let endings = ["/__init__.py", ".py", ".pyi"];
    let here = file.parent()?;
    if dots > 0 {
        let mut at = here;
        for _ in 1..dots {
            at = at.parent()?;
        }
        let base = if rest.is_empty() {
            at.to_path_buf()
        } else {
            at.join(&rest)
        };
        return first_file(root, &base, &endings);
    }
    [here.to_path_buf(), root.to_path_buf(), root.join("src")]
        .iter()
        .find_map(|base| first_file(root, &base.join(&rest), &endings))
}

/// The file that the import `specifier` of `file` names.
fn module_file(root: &Path, file: &Path, specifier: &str) -> Option<PathBuf> {
    match Family::of(file) {
        Family::Ecmascript => {
            let relative = specifier == "."
                || specifier == ".."
                || specifier.starts_with("./")
                || specifier.starts_with("../");
            // A query or a fragment (`?url`) is not of the name.
            let specifier = specifier
                .find(['?', '#'])
                .filter(|&at| at > 0)
                .map_or(specifier, |at| &specifier[..at]);
            if relative {
                es_file(root, &file.parent()?.join(specifier))
            } else {
                alias_file(root, file, specifier)
            }
        }
        Family::Python => python_file(root, file, specifier),
        Family::Cpp => {
            let beside = first_file(root, &file.parent()?.join(specifier), &[""]);
            beside.or_else(|| {
                let wanted = format!("/{specifier}");
                let found = files_apart(root)
                    .0
                    .into_iter()
                    .find(|path| path == specifier || path.ends_with(&wanted))?;
                Some(root.join(found))
            })
        }
        Family::Ruby | Family::Php => {
            first_file(root, &file.parent()?.join(specifier), &["", ".rb"])
        }
        _ => None,
    }
}

/// The import path in a line of `file` when the byte `column` is in it, or the module of a `mod` of Rust.
fn specifier_at(line: &str, column: usize, family: Family) -> Option<&str> {
    let pattern = match family {
        Family::Ecmascript => {
            r#"(?:\bfrom\s*|\brequire\s*\(\s*|\bimport\s*\(\s*|^\s*import\s+)(['"])([^'"\n]+)\1"#
        }
        Family::Cpp => r#"^\s*#\s*include\s*(")([^"\n]+)""#,
        Family::Python => r"^\s*from\s+()(\.+[\w.]*)\s+import\s+",
        Family::Ruby | Family::Php => {
            r#"\b(?:require_relative|require_once|require|include_once|include)\s*\(?\s*(['"])([^'"\n]+)\1"#
        }
        _ => return None,
    };
    let comment = line.trim_start();
    if comment.starts_with("//") || comment.starts_with("/*") {
        return None;
    }
    let pattern = Regex::new(pattern).ok()?;
    pattern.captures_iter(line).flatten().find_map(|found| {
        let inside = found.get(2)?;
        (inside.start() <= column && column <= inside.end()).then(|| inside.as_str())
    })
}

/// What an import binds to a name: the module, and the name there; none for the whole module.
#[derive(Debug, PartialEq, Eq)]
struct Import {
    module: String,
    name: Option<String>,
    default: bool,
}

/// The name that `item` (`a` or `a as b`) binds, when it is `name`: what it is called where it comes from.
fn bound(item: &str, name: &str) -> Option<String> {
    let item = item.trim();
    let item = item.strip_prefix("type ").unwrap_or(item).trim();
    match item.split_once(" as ") {
        Some((from, local)) => (local.trim() == name).then(|| from.trim().to_owned()),
        None => (item == name).then(|| name.to_owned()),
    }
}

fn es_import(text: &str, name: &str) -> Option<Import> {
    let pattern = Regex::new(
        r#"(?m)^[^\S\r\n]*import\s+(?:type\s+)?((?:[$\w]+\s*,\s*)?(?:\{[^};]{0,2048}\}|\*\s+as\s+[$\w]+)|[$\w]+)\s+from\s+['"]([^'"\n]{1,512})['"]"#,
    )
    .ok()?;
    pattern.captures_iter(text).flatten().find_map(|found| {
        let clause = found.get(1)?.as_str().trim();
        let module = found.get(2)?.as_str().to_owned();
        let (outer, inner) = match clause.split_once('{') {
            Some((outer, inner)) => (outer, Some(inner.trim_end_matches('}'))),
            None => (clause, None),
        };
        let outer = outer.trim().trim_end_matches(',').trim();
        if let Some((before, namespace)) = outer.split_once("* as ") {
            if namespace.trim() == name {
                return Some(Import {
                    module,
                    name: None,
                    default: false,
                });
            }
            let default = before.trim().trim_end_matches(',').trim();
            return (default == name).then(|| Import {
                module,
                name: Some(name.to_owned()),
                default: true,
            });
        }
        if let Some(from) = inner.and_then(|inner| inner.split(',').find_map(|i| bound(i, name))) {
            return Some(Import {
                module,
                name: Some(from),
                default: false,
            });
        }
        (outer == name).then(|| Import {
            module,
            name: Some(name.to_owned()),
            default: true,
        })
    })
}

fn python_import(text: &str, name: &str) -> Option<Import> {
    let pattern = Regex::new(
        r"(?m)^[^\S\r\n]*from\s+(\.*[\w.]*)\s+import\s+(?:\(([^)]{0,2048})\)|([^\n#]{1,512}))",
    )
    .ok()?;
    let from = pattern.captures_iter(text).flatten().find_map(|found| {
        let module = found.get(1)?.as_str().to_owned();
        let names = found.get(2).or_else(|| found.get(3))?.as_str();
        let names: Vec<&str> = names
            .lines()
            .map(|line| line.split('#').next().unwrap_or_default())
            .collect();
        let from = names.join(" ").split(',').find_map(|i| bound(i, name))?;
        Some(Import {
            module,
            name: Some(from),
            default: false,
        })
    });
    from.or_else(|| {
        // `import a.b` and `import a.b as c` bind a module.
        let pattern = Regex::new(r"(?m)^[^\S\r\n]*import\s+([\w.]+)(?:\s+as\s+(\w+))?").ok()?;
        pattern.captures_iter(text).flatten().find_map(|found| {
            let module = found.get(1)?.as_str();
            let local = found.get(2).map_or(module, |local| local.as_str());
            (local == name).then(|| Import {
                module: module.to_owned(),
                name: None,
                default: false,
            })
        })
    })
}

/// The `::`-paths that the `use`s of Rust write out, with the name each binds.
fn rust_uses(text: &str) -> Vec<(Vec<String>, String)> {
    fn spread(prefix: &[String], tree: &str, out: &mut Vec<(Vec<String>, String)>) {
        let tree = tree.trim();
        if let Some((head, rest)) = tree.split_once('{') {
            let mut path = prefix.to_vec();
            path.extend(
                head.split("::")
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(str::to_owned),
            );
            let inside = rest.strip_suffix('}').unwrap_or(rest);
            let (mut depth, mut from) = (0, 0);
            for (at, c) in inside.char_indices().chain([(inside.len(), ',')]) {
                match c {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    ',' if depth == 0 => {
                        spread(&path, &inside[from..at], out);
                        from = at + 1;
                    }
                    _ => {}
                }
            }
            return;
        }
        let (path, alias) = match tree.split_once(" as ") {
            Some((path, alias)) => (path, Some(alias.trim())),
            None => (tree, None),
        };
        let mut full = prefix.to_vec();
        full.extend(
            path.split("::")
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_owned),
        );
        if full.last().is_some_and(|last| last == "self") {
            full.pop();
        }
        if let Some(local) = alias.map(str::to_owned).or_else(|| full.last().cloned()) {
            out.push((full, local));
        }
    }
    let Ok(pattern) =
        Regex::new(r"(?m)^[^\S\r\n]*(?:pub(?:\([^)\r\n]{0,64}\))?\s+)?use\s+([^;]{1,2048});")
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for found in pattern.captures_iter(text).flatten() {
        if let Some(tree) = found.get(1) {
            spread(&[], tree.as_str(), &mut out);
        }
    }
    out
}

/// Where `name` is declared in the module at `file`, through its re-exports.
fn exported(root: &Path, file: &Path, name: &str, default: bool, hops: usize) -> Vec<Location> {
    let Some(text) = read(file) else {
        return Vec::new();
    };
    if default {
        let found = Regex::new(r"(?m)^[^\S\r\n]*export\s+default\b(?:\s+(?:async\s+)?(?:function\*?|class))?\s*([$\w]+)?")
            .ok()
            .and_then(|pattern| {
                let found = pattern.captures(&text).ok()??;
                let all = found.get(0)?;
                let (line, start, content) = line_at(&text, all.start());
                Some(found.get(1).map_or_else(
                    || vec![place(file, line, content, 0..0)],
                    |local| {
                        let named = declared(file, &text, local.as_str());
                        if named.is_empty() {
                            let name = local.start() - start..local.end() - start;
                            vec![place(file, line, content, name)]
                        } else {
                            named
                        }
                    },
                ))
            });
        return found.unwrap_or_else(|| vec![start_of(file.to_path_buf())]);
    }
    let found = declared(file, &text, name);
    if !found.is_empty() || Family::of(file) != Family::Ecmascript || hops == 0 {
        return found;
    }
    let Ok(pattern) = Regex::new(
        r#"(?m)^[^\S\r\n]*export\s+(?:type\s+)?(\{[^}]{0,2048}\}|\*)\s*from\s+['"]([^'"\n]+)['"]"#,
    ) else {
        return Vec::new();
    };
    for found in pattern.captures_iter(&text).flatten() {
        let (Some(clause), Some(module)) = (found.get(1), found.get(2)) else {
            continue;
        };
        let wanted = if clause.as_str() == "*" {
            Some(name.to_owned())
        } else {
            let inside = clause.as_str().trim_matches(['{', '}']);
            inside.split(',').find_map(|item| bound(item, name))
        };
        let Some(wanted) = wanted else {
            continue;
        };
        if let Some(next) = module_file(root, file, module.as_str()) {
            let default = wanted == "default";
            let through = exported(root, &next, &wanted, default, hops - 1);
            if !through.is_empty() {
                return through;
            }
        }
    }
    Vec::new()
}

/// What the imports of the file say about `name`.
fn imported(root: &Path, file: &Path, text: &str, name: &str) -> Vec<Location> {
    let family = Family::of(file);
    match family {
        Family::Ecmascript | Family::Python => {
            let import = if family == Family::Ecmascript {
                es_import(text, name)
            } else {
                python_import(text, name)
            };
            let Some(import) = import else {
                return Vec::new();
            };
            let Some(module) = module_file(root, file, &import.module) else {
                return Vec::new();
            };
            let Some(wanted) = import.name else {
                return vec![start_of(module)];
            };
            let found = exported(root, &module, &wanted, import.default, HOPS);
            if found.is_empty() && family == Family::Python {
                // `from package import name` may name a module of the package.
                let sub = format!("{}.{wanted}", import.module.trim_end_matches('.'));
                let sub = if import.module.ends_with('.') {
                    format!("{}{wanted}", import.module)
                } else {
                    sub
                };
                return module_file(root, file, &sub)
                    .map(start_of)
                    .into_iter()
                    .collect();
            }
            found
        }
        Family::Rust => {
            let used = rust_uses(text).into_iter().find(|(_, local)| local == name);
            let Some((path, _)) = used else {
                return Vec::new();
            };
            let parts: Vec<&str> = path.iter().map(String::as_str).collect();
            let Some((module, taken)) = rust_module(root, file, &parts) else {
                return Vec::new();
            };
            match parts.get(taken..).and_then(<[&str]>::last) {
                Some(wanted) => {
                    read(&module).map_or_default(|text| declared(&module, &text, wanted))
                }
                None => vec![start_of(module)],
            }
        }
        Family::Java => {
            let pattern = format!(
                r"(?m)^\s*import\s+(?:static\s+)?([\w.]+\.{});",
                regex_escape(name)
            );
            let path = Regex::new(&pattern).ok().and_then(|p| {
                p.captures(text)
                    .ok()?
                    .and_then(|c| Some(c.get(1)?.as_str().replace('.', "/")))
            });
            let Some(path) = path else {
                return Vec::new();
            };
            let wanted = format!("{path}.java");
            let Some(found) = files_apart(root)
                .0
                .into_iter()
                .find(|file| *file == wanted || file.ends_with(&format!("/{wanted}")))
            else {
                return Vec::new();
            };
            let module = root.join(found);
            read(&module).map_or_default(|text| declared(&module, &text, name))
        }
        _ => Vec::new(),
    }
}

/// The files of one directory that are of one package, for Go and Java.
fn siblings(file: &Path, name: &str) -> Vec<Location> {
    let family = Family::of(file);
    if !matches!(family, Family::Go | Family::Java) {
        return Vec::new();
    }
    let Some(entries) = file.parent().and_then(|p| fs::read_dir(p).ok()) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path != file && Family::of(path) == family)
        .collect();
    paths.sort();
    paths
        .iter()
        .filter_map(|path| Some((path, read(path)?)))
        .flat_map(|(path, text)| declared(path, &text, name))
        .collect()
}

/// How likely the file at `candidate` is to be what is meant from `current`; both from the top of the workspace.
fn score(candidate: &str, current: &str, name: &str) -> i32 {
    let fold = |name: &str| name.to_lowercase().replace(['-', '_'], "");
    let lower = candidate.to_lowercase();
    let file = lower.rsplit('/').next().unwrap_or_default();
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let mut score = 0;
    if fold(stem) == fold(name) {
        score += 40;
    } else if stem.contains(&name.to_lowercase()) {
        score += 18;
    }
    let directories = |path: &str| {
        let mut parts: Vec<String> = path.split('/').map(str::to_owned).collect();
        parts.pop();
        parts
    };
    let (here, there) = (directories(current), directories(candidate));
    let shared = here.iter().zip(&there).take_while(|(a, b)| a == b).count();
    score += i32::try_from(shared).unwrap_or(0) * 10;
    if shared == here.len() && shared == there.len() {
        score += 15;
    }
    let apart = |part: &String| {
        matches!(
            part.as_str(),
            "__tests__"
                | "__mocks__"
                | "test"
                | "tests"
                | "spec"
                | "specs"
                | "fixtures"
                | "fixture"
                | "mocks"
                | "mock"
                | "stories"
        )
    };
    let marked = file
        .split('.')
        .rev()
        .nth(1)
        .is_some_and(|middle| matches!(middle, "test" | "spec" | "stories" | "mock"));
    if there.iter().any(apart) || marked {
        score -= 35;
    }
    if file.split('.').rev().nth(1) == Some("d") {
        score -= 10;
    }
    score
}

/// The other files of the same language that write `name`, the likeliest first.
fn mentioning(root: &Path, file: &Path, name: &str, most: usize) -> Vec<(PathBuf, String)> {
    let family = Family::of(file);
    let current = file
        .strip_prefix(root)
        .map_or_default(|path| path.to_string_lossy().into_owned());
    let mut ranked: Vec<(i32, String)> = files_apart(root)
        .0
        .into_iter()
        .filter(|path| *path != current)
        .filter(|path| {
            let path = Path::new(path);
            Family::of(path) == family
                && (family != Family::Other || path.extension() == file.extension())
        })
        .map(|path| (score(&path, &current, name), path))
        .collect();
    ranked.sort_by(|(a, x), (b, y)| b.cmp(a).then_with(|| x.cmp(y)));
    ranked
        .into_iter()
        .filter_map(|(_, path)| {
            let path = root.join(path);
            let text = read(&path)?;
            text.contains(name).then_some((path, text))
        })
        .take(most)
        .collect()
}

/// Where what is at the byte `offset` of `file`, which holds `text`, is defined.
///
/// It is the file that an import path names, else the declarations of the name in the file, through its imports, among
/// the files of its package and at last in the workspace `root`. Only the declaration itself is answered for a name
/// that stands on it.
#[must_use]
pub fn definitions(root: &Path, file: &Path, text: &str, offset: usize) -> Vec<Location> {
    let family = Family::of(file);
    let (at, start, line) = line_at(text, offset);
    let column = offset.min(text.len()) - start;
    if let Some(specifier) = specifier_at(line, column, family)
        && let Some(module) = module_file(root, file, specifier)
    {
        return vec![start_of(module)];
    }
    let Some(range) = name_at(text, offset) else {
        return Vec::new();
    };
    let name = &text[range];
    if family == Family::Rust
        && Regex::new(&format!(
            r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+{}\s*;",
            regex_escape(name)
        ))
        .is_ok_and(|pattern| pattern.is_match(line).unwrap_or(false))
        && let Some(module) =
            modules_of(file).and_then(|d| first_file(root, &d.join(name), &[".rs", "/mod.rs"]))
    {
        return vec![start_of(module)];
    }
    let importing =
        matches!(
            line.split_whitespace().next(),
            Some("import" | "from" | "use" | "export" | "pub")
        ) && (line.contains("import") || line.contains("use ") || line.contains(" from "));
    let local = declared(file, text, name);
    let elsewhere: Vec<Location> = local
        .iter()
        .filter(|found| found.line != number(at + 1))
        .cloned()
        .collect();
    if !importing && !elsewhere.is_empty() {
        return elsewhere;
    }
    if !importing && !local.is_empty() {
        return local;
    }
    let through = imported(root, file, text, name);
    if !through.is_empty() {
        return through;
    }
    if !local.is_empty() {
        return local;
    }
    let beside = siblings(file, name);
    if !beside.is_empty() {
        return beside;
    }
    mentioning(root, file, name, DECLARING_FILES)
        .iter()
        .flat_map(|(path, text)| declared(path, text, name))
        .collect()
}

/// Whether the name at the byte `offset` stands where the file declares it, and nowhere else does.
#[must_use]
pub fn declares(file: &Path, text: &str, offset: usize) -> bool {
    let Some(range) = name_at(text, offset) else {
        return false;
    };
    let (line, start, content) = line_at(text, range.start);
    let here = place(file, line, content, range.start - start..range.end - start);
    declared(file, text, &text[range]) == [here]
}

/// The places where `name` is written as code.
fn written(path: &Path, text: &str, name: &str) -> Vec<Location> {
    let code = code_of(text, Family::of(path));
    let mut found = Vec::new();
    for (at, (line, code)) in text.split('\n').zip(code.split('\n')).enumerate() {
        for (start, _) in code.match_indices(name) {
            let end = start + name.len();
            if code[..start].chars().next_back().is_some_and(is_word)
                || code[end..].chars().next().is_some_and(is_word)
            {
                continue;
            }
            found.push(place(path, at, line, start..end));
        }
    }
    found
}

/// The name at the byte `offset` and the places that write it: those of the file first, then those of the workspace.
#[must_use]
pub fn references(root: &Path, file: &Path, text: &str, offset: usize) -> Vec<Location> {
    let Some(range) = name_at(text, offset) else {
        return Vec::new();
    };
    let name = &text[range];
    let mut found = written(file, text, name);
    if file.starts_with(root) {
        for (path, text) in mentioning(root, file, name, USING_FILES) {
            if found.len() >= MOST {
                break;
            }
            found.extend(written(&path, &text, name));
        }
    }
    found.truncate(MOST);
    found
}

/// The `(` that the byte `offset` is inside of, and how many commas of its own come before it.
fn open_call(code: &str, offset: usize) -> Option<(usize, usize)> {
    let mut depth = 0;
    let mut commas = 0;
    for (at, c) in code[..offset.min(code.len())].char_indices().rev() {
        match c {
            ')' | ']' | '}' => depth += 1,
            '(' if depth == 0 => return Some((at, commas)),
            '[' | '{' if depth == 0 => commas = 0,
            '(' | '[' | '{' => depth -= 1,
            ',' if depth == 0 => commas += 1,
            ';' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// The parameters between the parentheses that open at `open` of `label`, and where they close.
fn parameters(label: &str, code: &str, open: usize) -> Option<(Vec<Range<usize>>, usize)> {
    let mut depth = 0i32;
    let mut from = open + 1;
    let mut found = Vec::new();
    let mut push = |from: usize, to: usize| {
        let part = &label[from..to];
        let start = from + part.len() - part.trim_start().len();
        let end = from + part.trim_end().len();
        if start < end {
            found.push(start..end);
        }
    };
    let mut before = ' ';
    for (at, c) in code.char_indices().skip_while(|(at, _)| *at <= open) {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' if depth == 0 => {
                push(from, at);
                return Some((found, at));
            }
            // The head of an arrow closes nothing.
            '>' if before == '=' || before == '-' => {}
            ')' | ']' | '}' | '>' => depth -= 1,
            ',' if depth == 0 => {
                push(from, at);
                from = at + 1;
            }
            _ => {}
        }
        before = c;
    }
    None
}

/// How the function that is being called at the byte `offset` is declared.
#[must_use]
pub fn signature(root: &Path, file: &Path, text: &str, offset: usize) -> Option<Signature> {
    let family = Family::of(file);
    let code = code_of(text, family);
    let (open, commas) = open_call(&code, offset)?;
    // What is in the angle brackets is not of the name.
    let mut end = code[..open].trim_end().len();
    if code[..end].ends_with('>') {
        end = code[..end].rfind('<')?;
    }
    let name = name_at(text, end)?;
    if name.end != end {
        return None;
    }
    // A parenthesis of the language is no call.
    if matches!(
        &text[name.clone()],
        "if" | "for" | "while" | "switch" | "match" | "return" | "catch" | "elif" | "with"
    ) {
        return None;
    }
    let method = code[..name.start].ends_with('.');
    let declaration = definitions(root, file, text, name.start)
        .into_iter()
        .find(|found| found.length > 0)?;
    let owned;
    let source = if declaration.path == file {
        text
    } else {
        owned = read(&declaration.path)?;
        &owned
    };
    let line = source
        .split_inclusive('\n')
        .take(declaration.line as usize - 1)
        .map(str::len)
        .sum::<usize>();
    let start = line
        + source[line..]
            .char_indices()
            .nth(declaration.column as usize - 1)?
            .0;
    // A declaration that runs on is taken as far as a few lines.
    let rest: String = source[line..].split_inclusive('\n').take(12).collect();
    let at = start - line;
    let family = Family::of(&declaration.path);
    let rest_code = code_of(&rest, family);
    let paren = at + rest_code[at..].find('(')?;
    let (_, close) = parameters(&rest, &rest_code, paren)?;
    let tail = rest_code[close..]
        .find(['{', ';', '\n'])
        .map_or(rest.len(), |found| close + found);
    let whole = &rest[..tail];
    // One line, with the spaces between lines as one.
    let mut label = String::new();
    for part in whole.lines().map(str::trim).filter(|part| !part.is_empty()) {
        if !label.is_empty() && !label.ends_with('(') && !part.starts_with(')') {
            label.push(' ');
        }
        label.push_str(part);
    }
    let label = label.trim_end_matches(':').trim_end().to_owned();
    let label_code = code_of(&label, family);
    let named = label_code.find(&text[name])?;
    let paren = named + label_code[named..].find('(')?;
    let (mut found, _) = parameters(&label, &label_code, paren)?;
    // The receiver is not written in the call.
    if method
        && found.first().is_some_and(|p| {
            matches!(
                &label[p.clone()],
                "self" | "&self" | "&mut self" | "mut self" | "cls"
            )
        })
    {
        found.remove(0);
    }
    let active = commas.min(found.len().saturating_sub(1));
    Some(Signature {
        label,
        parameters: found,
        active,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{Location, definitions, references, signature};

    fn workspace(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            fs::write(path, text).expect("write");
        }
        root
    }

    /// The offset of `|` in the text of `file`, with the mark taken out.
    fn at(marked: &str) -> (String, usize) {
        let offset = marked.find('|').expect("a mark");
        (marked.replacen('|', "", 1), offset)
    }

    fn found(root: &Path, file: &str, marked: &str) -> Vec<(String, u32, u32)> {
        let (text, offset) = at(marked);
        definitions(root, &root.join(file), &text, offset)
            .into_iter()
            .map(
                |Location {
                     path, line, column, ..
                 }| {
                    let path = path.strip_prefix(root).expect("inside");
                    (path.display().to_string(), line, column)
                },
            )
            .collect()
    }

    fn one(path: &str, line: u32, column: u32) -> Vec<(String, u32, u32)> {
        vec![(path.to_owned(), line, column)]
    }

    #[test]
    fn imports_of_typescript_are_followed_to_the_declaration() {
        let root = workspace(
            "follow-ts",
            &[
                (
                    "src/util/format.ts",
                    "// format\nexport function format(a: string) {}\n",
                ),
                ("src/util/index.ts", "export * from './format'\n"),
                ("src/store.ts", "export default class Store {}\n"),
                (
                    "tsconfig.json",
                    "{ // paths\n \"compilerOptions\": { \"paths\": { \"@/*\": [\"src/*\"], }, } }",
                ),
            ],
        );
        let text = "import { format as f } from './util'\nimport Store from '@/store'\nf(1)\n";
        let mark = |at: &str, to: &str| text.replacen(at, to, 1);
        assert_eq!(
            found(&root, "src/a.ts", &mark("f(1)", "|f(1)")),
            one("src/util/format.ts", 2, 17)
        );
        assert_eq!(
            found(&root, "src/a.ts", &mark("'./util'", "'./ut|il'")),
            one("src/util/index.ts", 1, 1)
        );
        assert_eq!(
            found(&root, "src/a.ts", &mark("import Store", "import St|ore")),
            one("src/store.ts", 1, 22)
        );
        // Nothing leads out of the workspace.
        let outside = found(&root, "src/a.ts", "import x from '../../../etc/pass|wd'\n");
        assert_eq!(outside, []);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn modules_of_python_and_rust_are_followed() {
        let root = workspace(
            "follow-py",
            &[
                ("pkg/__init__.py", ""),
                ("pkg/shape.py", "class Square:\n    pass\n"),
                ("Cargo.toml", ""),
                ("src/lib.rs", "pub mod shape;\n"),
                ("src/shape.rs", "pub struct Circle;\n"),
            ],
        );
        assert_eq!(
            found(&root, "pkg/a.py", "from .shape import Square\nSqu|are()\n"),
            one("pkg/shape.py", 1, 7)
        );
        assert_eq!(
            found(&root, "main.py", "from pkg import sha|pe\n"),
            one("pkg/shape.py", 1, 1)
        );
        assert_eq!(
            found(
                &root,
                "src/main.rs",
                "use crate::shape::{Circle};\nfn f() { Cir|cle; }\n"
            ),
            one("src/shape.rs", 1, 12)
        );
        assert_eq!(
            found(&root, "src/lib.rs", "pub mod sha|pe;\n"),
            one("src/shape.rs", 1, 1)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn uses_are_found_outside_of_comments_and_strings() {
        let root = workspace(
            "uses",
            &[
                ("a.rs", ""),
                (
                    "b.rs",
                    "// run\nfn other() { run(); let running = \"run\"; }\n",
                ),
                ("c.py", "run()\n"),
            ],
        );
        let (text, offset) = at("fn r|un() {}\n/* run */\n");
        let uses: Vec<(String, u32, u32)> = references(&root, &root.join("a.rs"), &text, offset)
            .into_iter()
            .map(|found| {
                let name = found.path.file_name().expect("name");
                (
                    name.to_string_lossy().into_owned(),
                    found.line,
                    found.column,
                )
            })
            .collect();
        assert_eq!(
            uses,
            [("a.rs".to_owned(), 1, 4), ("b.rs".to_owned(), 2, 14)]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_signature_of_the_call_marks_the_parameter_that_is_written() {
        let root = workspace(
            "signature",
            &[(
                "lib.ts",
                "export function send(\n  to: string,\n  options: { a: number, b: number },\n  done: (x: number) => void\n): boolean {\n}\n",
            )],
        );
        let ask = |marked: &str| {
            let (text, offset) = at(marked);
            signature(&root, &root.join("a.ts"), &text, offset).map(|found| {
                let active = found.parameters[found.active].clone();
                (found.label.clone(), found.label[active].to_owned())
            })
        };
        let label = "export function send(to: string, options: { a: number, b: number }, done: (x: number) => void): boolean";
        let import = "import { send } from './lib'\n";
        let at_parameter = |call: &str| ask(&format!("{import}{call}"));
        assert_eq!(
            at_parameter("send(|"),
            Some((label.to_owned(), "to: string".to_owned()))
        );
        assert_eq!(
            at_parameter("send('a,b', f(1, 2), |").map(|found| found.1),
            Some("done: (x: number) => void".to_owned())
        );
        assert_eq!(at_parameter("send(1);|"), None);
        let (text, offset) =
            at("struct S;\nimpl S {\n    fn go(&self, n: u8) {}\n}\nfn f(s: S) { s.go(|) }\n");
        let found = signature(&root, &root.join("a.rs"), &text, offset).expect("signature");
        assert_eq!(
            &found.label[found.parameters[found.active].clone()],
            "n: u8"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
