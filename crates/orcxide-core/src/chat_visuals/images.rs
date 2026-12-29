// The local pictures a visual names, filled into the page, ported from Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/shared/native-chat/visuals/native-chat-visual-images.ts
//   src/shared/native-chat/visuals/native-chat-visual-image-loading.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The page is in a frame that reads no file of this computer, so what it names is put into it.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Read as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use regex::{Captures, Regex};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const ALL_MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_COUNT: usize = 32;
/// Uses filled in per page; later ones keep their path.
const MAX_REFS: usize = 256;
const SRC_MAX_LENGTH: usize = 1024;

/// What a placeholder says of a picture that is not shown.
#[derive(Debug, Clone, Copy)]
pub struct Labels<'a> {
    pub not_found: &'a str,
    pub not_an_image: &'a str,
    pub too_large: &'a str,
    pub unavailable: &'a str,
}

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("pattern")
}

static ATTRIBUTE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"\s([^\s"'<>/=]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+))"#));
static CSS_URL: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"(?i)url\(\s*(?:"([^"]*)"|'([^']*)'|([^"'()\s]*))\s*\)"#));
static CSS_COMMENT: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?s)/\*.*?(?:\*/|$)"));
/// Whole comments and strings, so a quote in a comment never shifts which quotes pair up.
static SCRIPT_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?s)//[^\n]*|/\*.*?(?:\*/|$)|"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'|`((?:\\.|[^`\\])*)`"#,
    )
});
static INNER_QUOTED: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#""([^"'\\\r\n<>]*)"|'([^"'\\\r\n<>]*)'"#));

fn image_extension(path: &str) -> Option<&'static str> {
    let (_, extension) = path.rsplit_once('.')?;
    let kinds = [
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("jpeg", "image/jpeg"),
        ("gif", "image/gif"),
        ("webp", "image/webp"),
        ("avif", "image/avif"),
        ("bmp", "image/bmp"),
        ("svg", "image/svg+xml"),
    ];
    kinds
        .iter()
        .find(|(name, _)| extension.eq_ignore_ascii_case(name))
        .map(|&(_, mime)| mime)
}

/// A local picture a page may name: absolute, `file:`, or relative inside the folder of the visuals.
fn local_path(path: &str) -> bool {
    if path.contains('?') || image_extension(path).is_none() {
        return false;
    }
    if path.split(['/', '\\']).any(|part| part == "..") {
        return false;
    }
    let absolute = path.starts_with("file://") || path.starts_with('/') && !path.starts_with("//");
    if absolute {
        return true;
    }
    // No part begins with a dot or a space, and a leading `#` stays a fragment.
    let relative = path.strip_prefix("./").unwrap_or(path);
    !relative.starts_with('#')
        && relative.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with(|c: char| c == '.' || c.is_whitespace())
                && !part.contains([':', '?', '\\'])
        })
}

/// `src` without a trailing query or fragment.
fn without_query(src: &str) -> &str {
    let base = src.split('?').next().unwrap_or(src);
    if base != src && local_path(base) {
        return base;
    }
    base.rmatch_indices('#')
        .map(|(at, _)| &base[..at])
        .find(|candidate| local_path(candidate))
        .unwrap_or(base)
}

fn is_source(src: &str) -> bool {
    !src.is_empty()
        && src.len() <= SRC_MAX_LENGTH
        && (local_path(src) || local_path(without_query(src)))
}

fn add(refs: &mut Vec<Range<usize>>, html: &str, range: Range<usize>) {
    if refs.len() < MAX_REFS && is_source(&html[range.clone()]) {
        refs.push(range);
    }
}

fn group<'h>(found: &Captures<'h>) -> Option<regex::Match<'h>> {
    (1..found.len()).find_map(|at| found.get(at))
}

/// CSS `url()` of `html[range]`, with its comments passed over.
fn css(refs: &mut Vec<Range<usize>>, html: &str, range: Range<usize>) {
    let blanked = CSS_COMMENT.replace_all(&html[range.clone()], |comment: &Captures<'_>| {
        " ".repeat(comment[0].len())
    });
    for found in CSS_URL.captures_iter(&blanked) {
        if let Some(value) = group(&found) {
            add(
                refs,
                html,
                range.start + value.start()..range.start + value.end(),
            );
        }
    }
}

/// A script's paths are as likely captions as sources: only `file:` URLs count there.
fn script(refs: &mut Vec<Range<usize>>, html: &str, range: Range<usize>) {
    let file_url = |value: &str| value.to_ascii_lowercase().starts_with("file://");
    for found in SCRIPT_TOKEN.captures_iter(&html[range.clone()]) {
        let Some(value) = group(&found) else { continue };
        let at = range.start + value.start();
        if file_url(value.as_str()) && is_source(value.as_str()) {
            add(refs, html, at..at + value.len());
            continue;
        }
        for inner in INNER_QUOTED.captures_iter(value.as_str()) {
            if let Some(inner) = group(&inner).filter(|m| file_url(m.as_str())) {
                add(refs, html, at + inner.start()..at + inner.end());
            }
        }
    }
}

fn srcset(refs: &mut Vec<Range<usize>>, html: &str, range: Range<usize>) {
    let value = &html[range.clone()];
    let mut at = 0;
    while at < value.len() {
        let rest = &value[at..];
        let skipped = rest.len() - rest.trim_start_matches([' ', '\t', '\n', '\r', ',']).len();
        at += skipped;
        let raw = value[at..].split_whitespace().next().unwrap_or_default();
        if raw.is_empty() {
            return;
        }
        let candidate = raw.trim_end_matches(',');
        add(
            refs,
            html,
            range.start + at..range.start + at + candidate.len(),
        );
        at += raw.len();
        if candidate.len() == raw.len() {
            at = value[at..]
                .find(',')
                .map_or(value.len(), |comma| at + comma + 1);
        }
    }
}

pub(super) fn tag_name(tag: &str) -> String {
    tag[1..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-'))
        .collect::<String>()
        .to_ascii_lowercase()
}

/// The `>` that ends the tag opened at `start`, past quoted values.
fn tag_end(html: &str, start: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut at = start + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'>' => return Some(at),
            quote @ (b'"' | b'\'') => {
                at += 1 + bytes[at + 1..].iter().position(|&b| b == quote)?;
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// Each tag of the page, comments passed over; `inside` says where the next one may begin.
pub(super) fn tags(html: &str, mut inside: impl FnMut(Range<usize>) -> usize) {
    let mut next = html.find('<');
    while let Some(at) = next {
        let after = |from: usize| html.get(from..)?.find('<').map(|found| from + found);
        if html[at..].starts_with("<!--") {
            next = html[at + 4..]
                .find("-->")
                .and_then(|end| after(at + 4 + end + 3));
            continue;
        }
        if !html[at + 1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            next = after(at + 1);
            continue;
        }
        let Some(end) = tag_end(html, at) else { return };
        next = after(inside(at..end + 1));
    }
}

/// The attributes of the tag `html[tag]`: the name in small letters, and where its value is.
pub(super) fn attributes(html: &str, tag: Range<usize>) -> Vec<(String, Range<usize>)> {
    ATTRIBUTE
        .captures_iter(&html[tag.clone()])
        .filter_map(|found| {
            let value = found
                .get(2)
                .or_else(|| found.get(3))
                .or_else(|| found.get(4))?;
            let name = found[1].to_ascii_lowercase();
            Some((name, tag.start + value.start()..tag.start + value.end()))
        })
        .collect()
}

fn in_tag(refs: &mut Vec<Range<usize>>, html: &str, tag: Range<usize>) {
    let link = matches!(tag_name(&html[tag.clone()]).as_str(), "a" | "link" | "area");
    for (name, value) in attributes(html, tag) {
        match name.as_str() {
            "style" => css(refs, html, value),
            "srcset" => srcset(refs, html, value),
            "href" | "xlink:href" if link => {}
            "src" | "href" | "xlink:href" | "poster" | "background" | "data-src" => {
                let text = &html[value.clone()];
                let start = value.start + text.len() - text.trim_start().len();
                add(refs, html, start..start + text.trim().len());
            }
            _ => {}
        }
    }
}

/// Where the page names pictures of this computer, in document order.
pub(super) fn references(html: &str) -> Vec<Range<usize>> {
    let mut refs = Vec::new();
    tags(html, |tag| {
        in_tag(&mut refs, html, tag.clone());
        let name = tag_name(&html[tag.clone()]);
        // Elements whose content is text: markup inside them never draws.
        if !matches!(
            name.as_str(),
            "script" | "style" | "textarea" | "title" | "xmp" | "noembed" | "noframes"
        ) {
            return tag.end;
        }
        let rest = html[tag.end..].to_ascii_lowercase();
        let close = rest.find(&format!("</{name}")).unwrap_or(rest.len());
        let body = tag.end..tag.end + close;
        let is_data = attributes(html, tag)
            .iter()
            .any(|(name, value)| name == "type" && !is_javascript(&html[value.clone()]));
        if name == "style" {
            css(&mut refs, html, body.clone());
        } else if name == "script" && !is_data {
            script(&mut refs, html, body.clone());
        }
        body.end
    });
    refs
}

fn is_javascript(kind: &str) -> bool {
    let kind = kind.to_ascii_lowercase();
    matches!(
        kind.as_str(),
        "" | "module"
            | "text/javascript"
            | "application/javascript"
            | "text/ecmascript"
            | "application/ecmascript"
    )
}

fn percent(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || b"-_.!~*".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
        out
    })
}

/// A visible stand-in that names the file and why it is not shown; safe inside any quote or `url()`.
fn placeholder(src: &str, message: &str) -> String {
    let bare = without_query(src);
    let name: Vec<char> = bare
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(bare)
        .chars()
        .collect();
    let name: String = if name.len() > 40 {
        let (start, end) = (&name[..18], &name[name.len() - 18..]);
        start.iter().chain([&'…']).chain(end).collect()
    } else {
        name.into_iter().collect()
    };
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    };
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"320\" height=\"120\" viewBox=\"0 0 320 120\" \
         font-family=\"system-ui,-apple-system,sans-serif\" font-size=\"13\"><rect x=\"0.5\" y=\"0.5\" \
         width=\"319\" height=\"119\" rx=\"8\" fill=\"#8881\" stroke=\"#8888\" stroke-dasharray=\"4 3\"/>\
         <g fill=\"none\" stroke=\"#888\" stroke-width=\"1.5\" stroke-linecap=\"round\" \
         stroke-linejoin=\"round\" transform=\"translate(148 24)\"><rect x=\"2\" y=\"2\" width=\"20\" \
         height=\"20\" rx=\"3\"/><circle cx=\"8.5\" cy=\"8.5\" r=\"1.5\"/><path d=\"m22 15-5-5L6 21M2 2l20 \
         20\"/></g><text x=\"160\" y=\"74\" text-anchor=\"middle\" fill=\"#888\" \
         font-weight=\"600\">{}</text><text x=\"160\" y=\"94\" text-anchor=\"middle\" \
         fill=\"#888\">{}</text></svg>",
        escape(message),
        escape(&name)
    );
    format!("data:image/svg+xml;charset=utf-8,{}", percent(&svg))
}

fn path_of(folder: &Path, src: &str) -> Option<PathBuf> {
    if src.starts_with("file://") {
        return url::Url::parse(src).ok()?.to_file_path().ok();
    }
    Some(folder.join(src))
}

/// The picture as a `data:` URI of at most `most` bytes, and its size.
fn read(folder: &Path, src: &str, most: u64, labels: Labels<'_>) -> Result<(String, u64), String> {
    let src = if local_path(src) {
        src
    } else {
        without_query(src)
    };
    let path = path_of(folder, src).ok_or(labels.unavailable)?;
    let found = fs::metadata(&path).map_err(|_| labels.not_found)?;
    let mime = image_extension(src).filter(|_| found.is_file());
    let mime = mime.ok_or(labels.not_an_image)?;
    if found.len() > most {
        return Err(labels.too_large.to_owned());
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .and_then(|file| file.take(most).read_to_end(&mut bytes))
        .map_err(|_| labels.unavailable)?;
    let size = bytes.len() as u64;
    Ok((
        format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
        size,
    ))
}

/// The page with each picture it names filled in, or a placeholder for one that can't be shown.
pub(super) fn filled(html: &str, folder: &Path, labels: Labels<'_>) -> String {
    let refs = references(html);
    let mut uses: BTreeMap<&str, u64> = BTreeMap::new();
    for range in &refs {
        *uses.entry(&html[range.clone()]).or_default() += 1;
    }
    let mut sources: BTreeMap<&str, String> = BTreeMap::new();
    // Charged per use, since each puts in its own copy.
    let mut budget = ALL_MAX_BYTES;
    let mut made = String::new();
    let mut at = 0;
    for range in &refs {
        let src = &html[range.clone()];
        if !sources.contains_key(src) {
            let count = uses[src];
            let most = MAX_BYTES.min(budget / count);
            let read = if sources.len() >= MAX_COUNT {
                Err(labels.unavailable.to_owned())
            } else {
                read(folder, src, most, labels)
            };
            let source = match read {
                Ok((uri, size)) => {
                    budget = budget.saturating_sub(size * count);
                    uri
                }
                Err(message) => placeholder(src, &message),
            };
            sources.insert(src, source);
        }
        made.push_str(&html[at..range.start]);
        made.push_str(&sources[src]);
        at = range.end;
    }
    made.push_str(&html[at..]);
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_page_draws_is_filled_in_and_what_it_only_says_is_not() {
        let html = "<!-- <img src=\"no.png\"> --><img alt=\"a.png\" src=\"a.png\" srcset=\"b.png 2x, c.png\">\
                    <a href=\"d.png\">x</a><style>p{background:url('e.png') /* url(f.png) */}</style>\
                    <script>const t='g.png', u=\"file:///h.png\"</script><img src=\"../i.png\">\
                    <img src=\"https://x/j.png\">";
        let found: Vec<&str> = references(html).into_iter().map(|r| &html[r]).collect();
        assert_eq!(found, ["a.png", "b.png", "c.png", "e.png", "file:///h.png"]);
        let folder =
            std::env::temp_dir().join(format!("orcxide-visual-images-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("directory");
        fs::write(folder.join("a.png"), "png").expect("written");
        let labels = Labels {
            not_found: "gone",
            not_an_image: "not",
            too_large: "large",
            unavailable: "no",
        };
        let made = filled("<img src=\"a.png\"><img src=\"z.png\">", &folder, labels);
        assert!(
            made.contains("data:image/png;base64,cG5n") && made.contains("gone"),
            "{made}"
        );
        let _ = fs::remove_dir_all(&folder);
    }
}
