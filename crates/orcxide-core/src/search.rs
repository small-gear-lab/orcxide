// The options of a search, how its include and exclude patterns are read, and how many matches are given follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/file-search/text-search.ts
//   src/shared/file-search/text-search-glob-patterns.ts
//   src/renderer/src/components/right-sidebar/file-explorer/content-search/file-search-include-pattern.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Finding text in the files of a workspace.

use std::fs;
use std::ops::Range;
use std::path::Path;

use fancy_regex::Regex;
use ignore::overrides::{Override, OverrideBuilder};

use crate::files::files;
use crate::git::{self, Error, Git, Local};

/// How many matching lines are given.
pub const HITS: usize = 2000;
/// How much of a line is given, in characters.
const WIDTH: usize = 200;
/// How much of it is before the match, when the match is far in.
const BEFORE: usize = 40;
/// The largest file that is looked into without git, in bytes.
const FILE: u64 = 5 * 1024 * 1024;

/// What is looked for, and where.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    /// Globs that are separated by commas; a folder also stands for what is under it.
    pub include: String,
    pub exclude: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// From `root`.
    pub path: String,
    pub line: u32,
    /// Where the match starts in the line, in characters from 1.
    pub column: u32,
    pub text: String,
    /// The match in `text`, in bytes; empty when it cannot be told.
    pub found: Range<usize>,
}

/// The patterns of a list. A comma in braces or brackets, or after a backslash, is part of its pattern.
fn split(patterns: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let (mut escaped, mut braces, mut brackets) = (false, 0_u32, false);
    for c in patterns.chars() {
        let last = out.len() - 1;
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' => brackets = true,
            ']' => brackets = false,
            '{' if !brackets => braces += 1,
            '}' if !brackets => braces = braces.saturating_sub(1),
            ',' if braces == 0 && !brackets => {
                out.push(String::new());
                continue;
            }
            _ => {}
        }
        out[last].push(c);
    }
    let trimmed = out.iter().map(|pattern| pattern.trim().to_owned());
    trimmed.filter(|pattern| !pattern.is_empty()).collect()
}

/// The patterns that one with `{a,b}` stands for, which git does not read.
fn spread(pattern: &str) -> Vec<String> {
    let mut escaped = false;
    let opening = pattern.char_indices().find(|&(_, c)| {
        let found = c == '{' && !escaped;
        escaped = c == '\\' && !escaped;
        found
    });
    let Some((open, _)) = opening else {
        return vec![pattern.to_owned()];
    };
    let mut depth = 0_u32;
    let mut commas = vec![open];
    for (at, c) in pattern.char_indices().skip_while(|&(at, _)| at < open) {
        match c {
            '{' => depth += 1,
            ',' if depth == 1 => commas.push(at),
            '}' if depth == 1 => {
                commas.push(at);
                let (before, after) = (&pattern[..open], &pattern[at + 1..]);
                return commas
                    .windows(2)
                    .flat_map(|pair| {
                        let one = &pattern[pair[0] + 1..pair[1]];
                        spread(&format!("{before}{one}{after}"))
                    })
                    .collect();
            }
            '}' => depth -= 1,
            _ => {}
        }
    }
    // It is not closed: it stands for itself.
    vec![pattern.to_owned()]
}

/// A glob as git and ripgrep take it, so that the name of a folder also selects what is under it. `./` is the top,
/// and a `/` at the end leaves only what is under it.
fn expand(glob: &str) -> Vec<String> {
    let rooted = glob.strip_prefix("./").or_else(|| glob.strip_prefix('/'));
    let trimmed = rooted.unwrap_or(glob).trim_end_matches('/');
    if trimmed.is_empty() {
        return Vec::new();
    }
    let pattern = if rooted.is_some() || trimmed.contains('/') {
        trimmed.to_owned()
    } else {
        format!("**/{trimmed}")
    };
    let under = format!("{pattern}/**");
    if glob.ends_with('/') {
        vec![under]
    } else {
        vec![pattern, under]
    }
}

/// The globs to include and to exclude. A pattern to include that starts with `!` excludes.
fn globs(query: &Query) -> (Vec<String>, Vec<String>) {
    let (mut include, mut exclude) = (Vec::new(), Vec::new());
    for pattern in split(&query.include).iter().flat_map(|p| spread(p)) {
        match pattern.strip_prefix('!') {
            Some(negated) => exclude.extend(expand(negated)),
            None => include.extend(expand(&pattern)),
        }
    }
    let excluded = split(&query.exclude);
    exclude.extend(
        excluded
            .iter()
            .flat_map(|p| spread(p))
            .flat_map(|p| expand(&p)),
    );
    (include, exclude)
}

/// What marks the match in a line.
fn marker(query: &Query) -> Result<Regex, Error> {
    let mut pattern = if query.regex {
        query.text.clone()
    } else {
        fancy_regex::escape(&query.text).into_owned()
    };
    if query.whole_word {
        pattern = format!(r"(?<!\w)(?:{pattern})(?!\w)");
    }
    if !query.case_sensitive {
        pattern = format!("(?i){pattern}");
    }
    Regex::new(&pattern).map_err(|error| {
        Error::Invalid(crate::words::said(
            "not a regular expression: {}",
            &[&error.to_string()],
        ))
    })
}

fn hit(path: &str, line: u32, text: &str, marker: Option<&Regex>) -> Hit {
    let found = marker.and_then(|marker| marker.find(text).ok().flatten());
    let (start, end) = found.map_or((0, 0), |found| (found.start(), found.end()));
    let column = text[..start].chars().count();
    // Indentation is left out, and much that is far before the match.
    let indent = text.len() - text.trim_start().len();
    let far = text[..start].char_indices().rev().nth(BEFORE - 1);
    let from = indent
        .max(far.map_or(0, |(at, _)| at))
        .min(start.max(indent));
    let shown: String = text[from..].trim_end().chars().take(WIDTH).collect();
    let at = |offset: usize| offset.saturating_sub(from).min(shown.len());
    Hit {
        path: path.to_owned(),
        line,
        column: u32::try_from(column + 1).unwrap_or(1),
        found: at(start)..at(end),
        text: shown,
    }
}

/// The lines under `root` that match. Ignored files are not looked into.
///
/// # Errors
///
/// When the query is not a regular expression though it is to be one, or `git` fails on a repository.
pub fn search(root: &Path, query: &Query) -> Result<Vec<Hit>, Error> {
    if query.text.is_empty() {
        return Ok(Vec::new());
    }
    if git::run(root, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return walk(root, query);
    }
    search_with(&Local, root, query)
}

/// As [`search`], in a repository that `git` answers for.
///
/// # Errors
///
/// As [`search`], and when `root` is in no repository.
pub fn search_with(git: &dyn Git, root: &Path, query: &Query) -> Result<Vec<Hit>, Error> {
    if query.text.is_empty() {
        return Ok(Vec::new());
    }
    // Perl's expressions are what is typed elsewhere; a git that was built without them has the extended ones.
    let found = match grep(git, root, query, "--perl-regexp") {
        Err(Error::Git(said)) if query.regex && said.contains("PCRE") => {
            grep(git, root, query, "--extended-regexp")
        }
        found => found,
    }?;
    // The expressions of git and these can differ: such a line is shown without its match marked.
    let marker = marker(query).ok();
    Ok(found
        .lines()
        .filter_map(|record| {
            let mut fields = record.splitn(3, '\0');
            let (path, line) = (fields.next()?, fields.next()?.parse().ok()?);
            Some(hit(path, line, fields.next()?, marker.as_ref()))
        })
        .take(HITS)
        .collect())
}

fn grep(git: &dyn Git, root: &Path, query: &Query, expressions: &str) -> Result<String, Error> {
    let mut arguments = vec![
        "grep",
        "--line-number",
        "--null",
        "-I",
        "--untracked",
        "--no-textconv",
        "--no-color",
    ];
    if !query.case_sensitive {
        arguments.push("--ignore-case");
    }
    if query.whole_word {
        arguments.push("--word-regexp");
    }
    arguments.push(if query.regex {
        expressions
    } else {
        "--fixed-strings"
    });
    arguments.extend(["-e", &query.text, "--"]);
    let (include, exclude) = globs(query);
    let include = include.iter().map(|glob| format!(":(glob){glob}"));
    let exclude = exclude.iter().map(|glob| format!(":(exclude,glob){glob}"));
    let paths: Vec<String> = include.chain(exclude).collect();
    arguments.extend(paths.iter().map(String::as_str));
    match git.run_lossy(root, &arguments) {
        // It ends with 1 and says nothing when nothing matches.
        Err(Error::Git(said)) if said.is_empty() => Ok(String::new()),
        found => found,
    }
}

/// The same choice of files where there is no git.
fn chosen(root: &Path, query: &Query) -> Result<Override, Error> {
    let invalid = |error: ignore::Error| Error::Invalid(error.to_string());
    let mut chosen = OverrideBuilder::new(root);
    let (include, exclude) = globs(query);
    for glob in include {
        chosen.add(&glob).map_err(invalid)?;
    }
    for glob in exclude {
        chosen.add(&format!("!{glob}")).map_err(invalid)?;
    }
    chosen.build().map_err(invalid)
}

fn walk(root: &Path, query: &Query) -> Result<Vec<Hit>, Error> {
    let marker = marker(query)?;
    let chosen = chosen(root, query)?;
    let mut hits = Vec::new();
    for path in files(root) {
        let file = root.join(&path);
        if chosen.matched(&path, false).is_ignore()
            || fs::metadata(&file).map_or(true, |m| m.len() > FILE)
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let matching = (1..)
            .zip(text.lines())
            .filter(|(_, line)| marker.is_match(line).unwrap_or(false));
        hits.extend(matching.map(|(number, line)| hit(&path, number, line, Some(&marker))));
        if hits.len() >= HITS {
            hits.truncate(HITS);
            break;
        }
    }
    Ok(hits)
}

#[cfg(test)]
mod tests;
