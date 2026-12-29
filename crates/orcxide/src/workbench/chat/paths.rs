// Making the paths that a message names into links follows Orca (https://github.com/stablyai/orca), commit
// 2f15851a3:
//   src/renderer/src/components/comment-markdown/CommentMarkdown.tsx
//   src/renderer/src/components/native-chat/links/actions/native-chat-file-link.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The files a message names, made into links when they are there.

use std::env;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::ops::Range;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};

use orcxide_core::{Message, quoted_reply};
use orcxide_terminal::{Target, mentions};

use super::issue_links::{self, Repository};

/// Where the paths that are written are looked from.
pub(super) struct Base<'a> {
    pub directory: &'a Path,
    pub home: Option<PathBuf>,
    /// The repository on GitHub whose issues are named by their numbers.
    pub issues: Option<Repository>,
    /// Whether a file is at a path: of this machine, or of the host that the chat is of.
    pub is_there: &'a dyn Fn(&Path) -> bool,
}

impl<'a> Base<'a> {
    pub(super) fn here(directory: &'a Path) -> Self {
        Self {
            directory,
            home: env::var_os("HOME").map(PathBuf::from),
            issues: None,
            is_there: &Path::is_file,
        }
    }

    /// The file that the first reading that is there names, as the address a click opens.
    fn address(&self, targets: &[Target]) -> Option<String> {
        targets.iter().find_map(|target| {
            let Target::File {
                path, line, column, ..
            } = target
            else {
                return None;
            };
            let path = match path.strip_prefix("~/") {
                Some(rest) => self.home.as_ref()?.join(rest),
                None => self.directory.join(path),
            };
            // Without the `.` of `./src`.
            let path: PathBuf = path.components().collect();
            (self.is_there)(&path).then(|| address(&path, *line, *column))
        })
    }
}

/// `file://` with the path escaped, so that nothing of it is read as Markdown, and the line after it.
fn address(path: &Path, line: Option<u32>, column: Option<u32>) -> String {
    let mut address = String::from("file://");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"/._-".contains(&byte) {
            address.push(char::from(byte));
        } else {
            let _ = write!(address, "%{byte:02X}");
        }
    }
    if let Some(line) = line {
        let _ = write!(address, "#L{line}");
        if let Some(column) = column {
            let _ = write!(address, "C{column}");
        }
    }
    address
}

/// The words as the text of a link, with nothing in them read as Markdown.
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\`*_[]~<".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// The parts of a line of Markdown: what stands in backticks, what is a link already, and plain words.
enum Part {
    Words(Range<usize>),
    /// With the backticks, and what is between them.
    Code(Range<usize>, Range<usize>),
    Kept(Range<usize>),
}

fn parts(line: &str) -> Vec<Part> {
    let bytes = line.as_bytes();
    let mut parts = Vec::new();
    let (mut plain, mut at) = (0, 0);
    while at < bytes.len() {
        let kept = match bytes[at] {
            b'`' => {
                let ticks = bytes[at..].iter().take_while(|&&b| b == b'`').count();
                let fence = &line[at..at + ticks];
                let inside = at + ticks;
                line[inside..].find(fence).map(|length| {
                    let end = inside + length + ticks;
                    (end, Some(inside..inside + length))
                })
            }
            // `[text](target)` and `![text](target)`.
            b'[' => line[at..].find("](").and_then(|middle| {
                let target = at + middle + 2;
                line[target..].find(')').map(|end| (target + end + 1, None))
            }),
            b'<' => line[at..].find('>').map(|end| (at + end + 1, None)),
            _ => None,
        };
        let Some((end, code)) = kept else {
            // A run of backticks that is not closed is words, all of it.
            at += if bytes[at] == b'`' {
                bytes[at..].iter().take_while(|&&b| b == b'`').count()
            } else {
                1
            };
            continue;
        };
        if plain < at {
            parts.push(Part::Words(plain..at));
        }
        parts.push(code.map_or(Part::Kept(at..end), |inside| Part::Code(at..end, inside)));
        (plain, at) = (end, end);
    }
    if plain < bytes.len() {
        parts.push(Part::Words(plain..bytes.len()));
    }
    parts
}

fn linked_line(line: &str, from: &Base<'_>, out: &mut String) -> bool {
    let mut changed = false;
    for part in parts(line) {
        match part {
            Part::Kept(range) => out.push_str(&line[range]),
            Part::Code(all, inside) => {
                let code = line[inside].trim();
                // The whole of what is in backticks, or nothing of it.
                let found = mentions(code)
                    .into_iter()
                    .find(|(range, _)| *range == (0..code.len()))
                    .and_then(|(_, targets)| from.address(&targets));
                if let Some(address) = found {
                    let _ = write!(out, "[{}]({address})", &line[all]);
                    changed = true;
                } else {
                    out.push_str(&line[all]);
                }
            }
            Part::Words(range) => {
                let words = &line[range];
                let mut written = 0;
                for (range, address) in links_in(words, from) {
                    out.push_str(&words[written..range.start]);
                    let _ = write!(out, "[{}]({address})", escaped(&words[range.clone()]));
                    written = range.end;
                    changed = true;
                }
                out.push_str(&words[written..]);
            }
        }
    }
    changed
}

/// The files and the issues that plain words name, in the order they stand.
fn links_in(words: &str, from: &Base<'_>) -> Vec<(Range<usize>, String)> {
    let mut links: Vec<(Range<usize>, String)> = mentions(words)
        .into_iter()
        .filter_map(|(range, targets)| Some((range, from.address(&targets)?)))
        .collect();
    let issues = from.issues.as_ref();
    for (range, address) in issues.map_or_else(Vec::new, |of| issue_links::mentioned(words, of)) {
        let taken = links
            .iter()
            .any(|(file, _)| file.start < range.end && range.start < file.end);
        if !taken {
            links.push((range, address));
        }
    }
    links.sort_by_key(|(range, _)| range.start);
    links
}

/// Where the address of a link leads: the file, and the line and column after `#L`. None for an address of the web.
pub(super) fn followed(address: &str, directory: Option<&Path>) -> Option<Place> {
    named(address, directory).filter(|place| place.path.is_file())
}

/// The file that the address of a link names, whether it is there or not.
pub(super) fn named(address: &str, directory: Option<&Path>) -> Option<Place> {
    let (path, at) = match address.strip_prefix("file://") {
        Some(rest) => rest
            .split_once("#L")
            .map_or((rest, None), |(path, at)| (path, Some(at))),
        None if address.contains("://") || address.starts_with(['#', '?']) => return None,
        None => address
            .split_once("#L")
            .map_or((address, None), |(path, at)| (path, Some(at))),
    };
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let escaped = (byte == b'%')
            .then(|| after.get(..2))
            .flatten()
            .and_then(|two| u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok());
        if let Some(escaped) = escaped {
            bytes.push(escaped);
            rest = &after[2..];
        } else {
            bytes.push(byte);
            rest = after;
        }
    }
    let path = PathBuf::from(OsString::from_vec(bytes));
    let path = match directory {
        Some(directory) => directory.join(path),
        None => path,
    };
    let number = |text: &str| text.parse().ok();
    let (line, column) = at.map_or((None, None), |at| {
        at.split_once('C').map_or_else(
            || (number(at), None),
            |(line, column)| (number(line), number(column)),
        )
    });
    Some(Place { path, line, column })
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// What [`linked`] makes of what was said; a reply without the quote of what it answers.
pub(super) fn linked_messages(messages: &[Message], from: &Base<'_>) -> Vec<Option<String>> {
    messages
        .iter()
        .map(|message| {
            if message.tool || message.aside.is_some() {
                return None;
            }
            let quoted = message
                .from_user
                .then(|| quoted_reply(&message.text))
                .flatten();
            linked(quoted.map_or(&*message.text, |quoted| quoted.rest), from)
        })
        .collect()
}

/// The Markdown with the paths of files that are there made into links; none when there are none. Blocks of code
/// stay as they are.
pub(super) fn linked(markdown: &str, from: &Base<'_>) -> Option<String> {
    let mut out = String::with_capacity(markdown.len());
    let mut fence: Option<&str> = None;
    let mut changed = false;
    for line in markdown.split_inclusive('\n') {
        let row = line.trim_start();
        let mark = ["```", "~~~"].into_iter().find(|m| row.starts_with(m));
        match (fence, mark) {
            (None, Some(mark)) => fence = Some(mark),
            (Some(open), Some(mark)) if open == mark => fence = None,
            (None, None) if !line.starts_with("    ") && !line.starts_with('\t') => {
                changed |= linked_line(line, from, &mut out);
                continue;
            }
            _ => {}
        }
        out.push_str(line);
    }
    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::{Base, followed, linked};

    #[test]
    fn the_files_of_a_host_are_those_it_has() {
        let is_there = |path: &std::path::Path| path == std::path::Path::new("/w/src/a.rs");
        let from = Base {
            home: None,
            is_there: &is_there,
            ..Base::here(std::path::Path::new("/w"))
        };
        assert_eq!(
            linked("see src/a.rs and src/b.rs", &from),
            Some("see [src/a.rs](file:///w/src/a.rs) and src/b.rs".to_owned())
        );
    }

    #[test]
    fn paths_of_files_that_are_there_become_links() {
        let root = std::env::temp_dir().join(format!("orcxide-chat-paths-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).expect("created");
        std::fs::write(root.join("src/a_b.rs"), "").expect("written");
        let from = Base::here(&root);
        let at = format!("file://{}/src/a_b.rs", root.display());
        let of = |text: &str| linked(text, &from);
        assert_eq!(
            of("see src/a_b.rs:12:3."),
            Some(format!("see [src/a\\_b.rs:12:3]({at}#L12C3)."))
        );
        assert_eq!(
            of("in `./src/a_b.rs`"),
            Some(format!("in [`./src/a_b.rs`]({at})"))
        );
        // What is not there, code and links that are links already stay as they are.
        assert_eq!(of("src/b.rs and `cat src/a_b.rs`"), None);
        assert_eq!(of("```\nsrc/a_b.rs\n```\n    src/a_b.rs"), None);
        assert_eq!(of("[src/a_b.rs](https://e.example/src/a_b.rs)"), None);
        assert_eq!(of("``` src/a_b.rs"), None);
        // Issues are linked beside files, and not in code or in links.
        let issues = Base {
            issues: Some(super::Repository {
                owner: "o".to_owned(),
                name: "r".to_owned(),
                bare: true,
            }),
            ..Base::here(&root)
        };
        assert_eq!(
            linked("fixes #3, `#4`, [#5](x)", &issues),
            Some("fixes [#3](https://github.com/o/r/issues/3), `#4`, [#5](x)".to_owned())
        );
        let place = followed(&format!("{at}#L12C3"), None).expect("a file");
        assert_eq!((place.line, place.column), (Some(12), Some(3)));
        let relative = followed("src/a_b.rs#L2", Some(&root)).expect("a file");
        assert_eq!(
            (relative.path, relative.line),
            (root.join("src/a_b.rs"), Some(2))
        );
        assert_eq!(followed("https://e.example/src/a_b.rs", Some(&root)), None);
        std::fs::remove_dir_all(root).expect("removed");
    }
}
