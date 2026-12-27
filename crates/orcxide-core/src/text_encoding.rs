// The list of encodings, their names, and how one is chosen or guessed for a file that is not UTF-8 follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/shared/git/diff/git-diff-encoding.ts
//   src/main/git/source-control/diffs/git-diff-text-encoding.ts
//   src/main/git/source-control/diffs/legacy-single-byte-codepages.ts (in `text_encoding/code_pages.rs`)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
//! Text in other encodings than UTF-8.
//!
//! A file is saved in the encoding it was read in. The lines that were not changed are written back byte for byte,
//! with their ends, and a character that the encoding cannot hold stops the save.

use std::sync::Arc;

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::Encoding;
use similar::{Algorithm, DiffTag, capture_diff_slices};

mod code_pages;

/// The encodings that can be chosen, by the names Orca gives them, with what is shown of each, as Orca shows it.
pub const ENCODINGS: &[(&str, &str)] = &[
    ("utf8", "UTF-8"),
    ("utf16le", "UTF-16le"),
    ("utf16be", "UTF-16be"),
    ("gbk", "GBK"),
    ("gb18030", "GB18030"),
    ("gb2312", "GB2312"),
    ("cp950", "Big5 (CP950)"),
    ("big5hkscs", "big5hkscs"),
    ("shiftjis", "Shift JIS"),
    ("eucjp", "EUCJP"),
    ("euckr", "EUCKR"),
    ("windows1250", "Windows-1250"),
    ("windows1251", "Windows-1251"),
    ("windows1252", "Windows-1252"),
    ("windows1253", "Windows-1253"),
    ("windows1254", "Windows-1254"),
    ("windows1255", "Windows-1255"),
    ("windows1256", "Windows-1256"),
    ("windows1257", "Windows-1257"),
    ("windows1258", "Windows-1258"),
    ("windows874", "Windows-874"),
    ("iso88591", "ISO-8859-1"),
    ("iso88592", "ISO-8859-2"),
    ("iso88593", "ISO-8859-3"),
    ("iso88594", "ISO-8859-4"),
    ("iso88595", "ISO-8859-5"),
    ("iso88596", "ISO-8859-6"),
    ("iso88597", "ISO-8859-7"),
    ("iso88598", "ISO-8859-8"),
    ("iso88599", "ISO-8859-9"),
    ("iso885910", "ISO-8859-10"),
    ("iso885911", "ISO-8859-11"),
    ("iso885913", "ISO-8859-13"),
    ("iso885914", "ISO-8859-14"),
    ("iso885915", "ISO-8859-15"),
    ("iso885916", "ISO-8859-16"),
    ("macroman", "macroman"),
    ("cp437", "CP437"),
    ("cp850", "CP850"),
    ("cp852", "CP852"),
    ("cp857", "CP857"),
    ("cp865", "CP865"),
    ("cp866", "CP866"),
    ("cp1125", "CP1125"),
    ("koi8r", "KOI8R"),
    ("koi8u", "KOI8U"),
    ("koi8ru", "KOI8RU"),
    ("koi8t", "KOI8T"),
];

const UTF8_BOM: &[u8] = &[0xef, 0xbb, 0xbf];
const UTF16_LE_BOM: &[u8] = &[0xff, 0xfe];
const UTF16_BE_BOM: &[u8] = &[0xfe, 0xff];
/// How much of a file is looked at to guess its encoding.
const SAMPLE: usize = 8 * 1024;
/// What is taken before the first letter that is not ASCII, when that is far into the file: without some plain text
/// before it, a lone accent reads as Cyrillic.
const LEAD: usize = 1024;

/// How a file that is not UTF-8 is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    /// The encoding that is tried first, by its name in [`ENCODINGS`].
    pub encoding: &'static str,
    /// Guess it when that one does not hold the file.
    pub guess: bool,
}

impl Default for Reading {
    fn default() -> Self {
        Self {
            encoding: "utf8",
            guess: true,
        }
    }
}

/// The name in [`ENCODINGS`] that is `name`; UTF-8 for one that is not there.
#[must_use]
pub fn known(name: &str) -> &'static str {
    ENCODINGS
        .iter()
        .find(|(id, _)| *id == name)
        .map_or("utf8", |(id, _)| id)
}

/// What is shown of an encoding.
#[must_use]
pub fn label(name: &str) -> &'static str {
    ENCODINGS
        .iter()
        .find(|(id, _)| *id == name)
        .map_or("UTF-8", |(_, label)| label)
}

#[derive(Clone, Copy)]
enum Codec {
    Table(&'static Encoding),
    /// Each byte is the character of its number. WHATWG reads this name as Windows-1252.
    Latin1,
    Utf16 {
        little: bool,
    },
    /// What each byte from 0x80 is.
    High(&'static str),
}

fn codec(name: &str) -> Codec {
    let table = |label: &str| {
        Codec::Table(Encoding::for_label(label.as_bytes()).unwrap_or(encoding_rs::UTF_8))
    };
    match name {
        "utf16le" => Codec::Utf16 { little: true },
        "utf16be" => Codec::Utf16 { little: false },
        "iso88591" => Codec::Latin1,
        "iso88599" => table("windows-1254"),
        "gbk" => table("gbk"),
        "gb18030" | "gb2312" => table("gb18030"),
        "cp950" | "big5hkscs" => table("big5"),
        "shiftjis" => table("shift_jis"),
        "eucjp" => table("euc-jp"),
        "euckr" => table("euc-kr"),
        "windows874" | "iso885911" => table("windows-874"),
        "iso88592" => table("iso-8859-2"),
        "iso88593" => table("iso-8859-3"),
        "iso88594" => table("iso-8859-4"),
        "iso88595" => table("iso-8859-5"),
        "iso88596" => table("iso-8859-6"),
        "iso88597" => table("iso-8859-7"),
        "iso88598" => table("iso-8859-8"),
        "iso885910" => table("iso-8859-10"),
        "iso885913" => table("iso-8859-13"),
        "iso885914" => table("iso-8859-14"),
        "iso885915" => table("iso-8859-15"),
        "iso885916" => table("iso-8859-16"),
        "macroman" => table("macintosh"),
        "cp866" => table("ibm866"),
        "koi8r" => table("koi8-r"),
        "koi8u" => table("koi8-u"),
        name => code_pages::table(name)
            .map_or_else(|| table(&name.replace("windows", "windows-")), Codec::High),
    }
}

/// The text of `bytes` in one encoding, without a byte order mark; nothing when they are not of it.
fn decode_part(bytes: &[u8], name: &str) -> Option<String> {
    let text = match codec(name) {
        Codec::Latin1 => bytes.iter().map(|&byte| char::from(byte)).collect(),
        Codec::High(high) => {
            let high: Vec<char> = high.chars().collect();
            let of = |&byte: &u8| {
                byte.checked_sub(0x80).map_or_else(
                    || Some(char::from(byte)),
                    |at| high.get(usize::from(at)).copied(),
                )
            };
            bytes
                .iter()
                .map(|byte| of(byte).filter(|&c| c != char::REPLACEMENT_CHARACTER))
                .collect::<Option<String>>()?
        }
        Codec::Table(table) => table
            .decode_without_bom_handling_and_without_replacement(bytes)?
            .into_owned(),
        Codec::Utf16 { little } => {
            let (pairs, rest) = bytes.as_chunks::<2>();
            if !rest.is_empty() {
                return None;
            }
            let units = pairs.iter().map(|&pair| {
                if little {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                }
            });
            char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .ok()?
        }
    };
    // Binary files are not text.
    (!text.contains('\0')).then_some(text)
}

/// One line of a file in the encoding of the file, with its end; nothing when it is not of it.
#[must_use]
pub fn decode_line(bytes: &[u8], name: &str) -> Option<String> {
    decode_part(bytes, name)
}

/// The bytes of `text` in one encoding.
///
/// # Errors
///
/// The first character that the encoding cannot hold.
fn encode_part(text: &str, name: &str) -> Result<Vec<u8>, char> {
    let missing = |text: &str, holds: &dyn Fn(&str) -> bool| {
        text.chars()
            .find(|c| !holds(c.encode_utf8(&mut [0; 4])))
            .unwrap_or(char::REPLACEMENT_CHARACTER)
    };
    match codec(name) {
        Codec::Latin1 => text
            .chars()
            .map(|c| u8::try_from(c).map_err(|_| c))
            .collect(),
        Codec::High(high) => text
            .chars()
            .map(|c| {
                if c.is_ascii() {
                    return u8::try_from(c).map_err(|_| c);
                }
                high.chars()
                    .position(|held| held == c && c != char::REPLACEMENT_CHARACTER)
                    .and_then(|at| u8::try_from(at + 0x80).ok())
                    .ok_or(c)
            })
            .collect(),
        Codec::Utf16 { little } => Ok(text
            .encode_utf16()
            .flat_map(|unit| {
                if little {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                }
            })
            .collect()),
        Codec::Table(table) => {
            let (bytes, _, lost) = table.encode(text);
            if lost {
                Err(missing(text, &|one| !table.encode(one).2))
            } else {
                Ok(bytes.into_owned())
            }
        }
    }
}

/// A file as it was read, which is what it takes to write it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    /// By its name in [`ENCODINGS`].
    pub encoding: &'static str,
    /// It starts with a byte order mark.
    pub bom: bool,
    /// What the file holds.
    pub bytes: Arc<[u8]>,
}

impl Form {
    /// That of a file that is not there yet.
    #[must_use]
    pub fn new(encoding: &str, bom: bool) -> Self {
        Self {
            encoding: known(encoding),
            bom,
            bytes: Arc::from([]),
        }
    }

    /// That of a file that is gone, from what was noted of it.
    #[must_use]
    pub fn of_lost(encoding: &str, bom: bool, crlf: bool) -> Self {
        let mut form = Self::new(encoding, bom);
        if crlf {
            let end = encode_part("\r\n", form.encoding).unwrap_or_default();
            form.bytes = [form.mark(), &end].concat().into();
        }
        form
    }

    /// Whether its lines end with a carriage return too, as most of them do.
    #[must_use]
    pub fn ends_crlf(&self) -> bool {
        usual_end(&lines_of(self), "\n") == "\r\n"
    }

    const fn mark(&self) -> &'static [u8] {
        match (self.bom, self.encoding.as_bytes()) {
            (false, _) => &[],
            (true, b"utf16le") => UTF16_LE_BOM,
            (true, b"utf16be") => UTF16_BE_BOM,
            (true, _) => UTF8_BOM,
        }
    }

    fn body(&self) -> &[u8] {
        self.bytes.strip_prefix(self.mark()).unwrap_or(&self.bytes)
    }
}

/// The lines of a file, each with its line feed, as bytes.
fn raw_lines<'a>(bytes: &'a [u8], encoding: &str) -> Vec<&'a [u8]> {
    let (width, feed): (usize, &[u8]) = match encoding {
        "utf16le" => (2, &[b'\n', 0]),
        "utf16be" => (2, &[0, b'\n']),
        _ => (1, b"\n"),
    };
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, unit) in bytes.chunks(width).enumerate() {
        if unit == feed {
            let end = (index + 1) * width;
            lines.push(&bytes[start..end]);
            start = end;
        }
    }
    if start < bytes.len() {
        lines.push(&bytes[start..]);
    }
    lines
}

/// The text of the whole file in the encoding of the form, with `\n` for every line end.
fn text_of(form: &Form) -> Option<String> {
    decode_part(form.body(), form.encoding).map(|text| text.replace("\r\n", "\n"))
}

/// What of `bytes` the encoding is guessed from: its start, or, when that is all ASCII, what stands around the first
/// byte that is not.
fn sample(bytes: &[u8]) -> &[u8] {
    let from = match bytes.iter().position(|byte| !byte.is_ascii()) {
        Some(first) if first >= SAMPLE => first - LEAD,
        _ => 0,
    };
    &bytes[from..bytes.len().min(from + SAMPLE)]
}

/// Whether what is not ASCII is mostly UTF-8. A few bad bytes in a text of UTF-8 would else be taken for an old
/// encoding and garble the rest.
fn mostly_utf8(sample: &[u8]) -> bool {
    let text = String::from_utf8_lossy(sample);
    let others = || text.chars().filter(|c| !c.is_ascii());
    let bad = others()
        .filter(|&c| c == char::REPLACEMENT_CHARACTER)
        .count();
    others().count() > bad * 2
}

/// The guess of an encoding that is not UTF-8.
fn guessed(bytes: &[u8]) -> Option<&'static str> {
    let part = sample(bytes);
    let late = part.as_ptr() != bytes.as_ptr();
    if late && mostly_utf8(part) {
        return None;
    }
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    // A sample that ends inside the file may end inside a character, which the detector is told by `false`.
    detector.feed(part, part.len() == bytes.len());
    let found = detector.guess(None, Utf8Detection::Deny).name();
    let name = match found {
        "Shift_JIS" => "shiftjis",
        "EUC-JP" => "eucjp",
        "EUC-KR" => "euckr",
        "GBK" => "gbk",
        "gb18030" => "gb18030",
        "Big5" => "cp950",
        "windows-874" => "windows874",
        "IBM866" => "cp866",
        "KOI8-U" => "koi8u",
        "KOI8-R" => "koi8r",
        "macintosh" => "macroman",
        other => {
            let plain = other.to_ascii_lowercase().replace('-', "");
            return ENCODINGS
                .iter()
                .find(|(id, _)| *id == plain)
                .map(|(id, _)| *id);
        }
    };
    Some(name)
}

/// Whether the high bytes of what would be UTF-16 are the controls that such a text is full of and a text of UTF-8
/// rarely holds. Tabs and line ends prove nothing, so that ASCII with a stray NUL stays binary.
fn has_utf16_high_bytes(bytes: &[u8], little: bool) -> bool {
    let part = &bytes[..bytes.len().min(SAMPLE)];
    let high = part.iter().skip(usize::from(little)).step_by(2);
    let controls = high
        .filter(|&&byte| byte < 0x09 || (0x0e..0x20).contains(&byte))
        .count();
    controls > part.len() / 4
}

/// A text of UTF-16 without a mark, when that encoding is the chosen one.
fn unmarked_utf16(bytes: &[u8], encoding: &'static str) -> Option<(String, Form)> {
    let little = match encoding {
        "utf16le" => true,
        "utf16be" => false,
        _ => return None,
    };
    if std::str::from_utf8(bytes).is_ok() && !has_utf16_high_bytes(bytes, little) {
        return None;
    }
    let form = Form {
        encoding,
        bom: false,
        bytes: Arc::from(bytes),
    };
    let text = text_of(&form)?;
    // Forced decoding does not turn the controls of a binary file into a text to edit.
    let binary = |c: char| matches!(c, '\u{1}'..='\u{8}' | '\u{b}' | '\u{e}'..='\u{1f}');
    (!text.contains(binary)).then_some((text, form))
}

/// The encoding and the mark of a file, and its text with `\n` for every line end.
///
/// A byte order mark decides it; then UTF-8 when the bytes are that, the encoding that is chosen, and a guess.
/// Nothing for what is not text in any of these.
#[must_use]
pub fn decode(bytes: &[u8], reading: Reading) -> Option<(String, Form)> {
    let as_form = |encoding: &'static str, bom: bool| {
        let form = Form {
            encoding,
            bom,
            bytes: Arc::from(bytes),
        };
        text_of(&form).map(|text| (text, form))
    };
    if bytes.starts_with(UTF8_BOM) {
        return as_form("utf8", true);
    }
    if bytes.starts_with(UTF16_LE_BOM) {
        return as_form("utf16le", true);
    }
    if bytes.starts_with(UTF16_BE_BOM) {
        return as_form("utf16be", true);
    }
    if let Some(read) = unmarked_utf16(bytes, reading.encoding) {
        return Some(read);
    }
    if std::str::from_utf8(bytes).is_ok() {
        return as_form("utf8", false);
    }
    // What holds a NUL is binary, whatever it could be read as.
    if bytes.contains(&0) {
        return None;
    }
    if !matches!(reading.encoding, "utf8" | "utf16le" | "utf16be")
        && let Some(read) = as_form(reading.encoding, false)
    {
        return Some(read);
    }
    reading
        .guess
        .then(|| guessed(bytes))
        .flatten()
        .and_then(|encoding| as_form(encoding, false))
}

/// The text of a file in the encoding that was chosen for it, whatever it looks like.
#[must_use]
pub fn decode_as(bytes: &[u8], encoding: &str) -> Option<(String, Form)> {
    let encoding = known(encoding);
    let mut form = Form {
        encoding,
        bom: true,
        bytes: Arc::from(bytes),
    };
    form.bom = bytes.starts_with(form.mark());
    text_of(&form).map(|text| (text, form))
}

/// Why a text is not written in the encoding of its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unmappable {
    pub character: char,
    /// The line that holds it, from 1.
    pub line: usize,
}

/// A line without its end, and the end: `""`, `"\n"` or `"\r\n"`.
fn parts(line: &str) -> (&str, &'static str) {
    line.strip_suffix("\r\n")
        .map(|text| (text, "\r\n"))
        .or_else(|| line.strip_suffix('\n').map(|text| (text, "\n")))
        .unwrap_or((line, ""))
}

/// A line of a file: its text, its end, and its bytes.
type Line<'a> = (String, &'static str, &'a [u8]);

fn lines_of(form: &Form) -> Vec<Line<'_>> {
    raw_lines(form.body(), form.encoding)
        .into_iter()
        .filter_map(|raw| {
            let line = decode_part(raw, form.encoding)?;
            let (text, end) = parts(&line);
            Some((text.to_owned(), end, raw))
        })
        .collect()
}

/// The end of most lines, and `otherwise` where no line has one.
fn usual_end(lines: &[Line], otherwise: &'static str) -> &'static str {
    let crlf = lines.iter().filter(|(_, end, _)| *end == "\r\n").count();
    let ended = lines.iter().filter(|(_, end, _)| !end.is_empty()).count();
    if ended == 0 {
        otherwise
    } else if crlf * 2 > ended {
        "\r\n"
    } else {
        "\n"
    }
}

/// The bytes that hold `text`, whose line ends are `\n`, in the form of the file.
///
/// The lines that are as they were keep their bytes and their ends. A new line ends as most lines of the file do,
/// and as `default_end` says when the file has no line end.
///
/// # Errors
///
/// When a new or changed line holds a character that the encoding cannot.
pub fn encode(text: &str, form: &Form, default_end: &'static str) -> Result<Vec<u8>, Unmappable> {
    let old = lines_of(form);
    let usual = usual_end(&old, default_end);
    let new: Vec<(&str, bool)> = text
        .split_inclusive('\n')
        .map(|line| {
            line.strip_suffix('\n')
                .map_or((line, false), |line| (line, true))
        })
        .collect();
    let before: Vec<&str> = old.iter().map(|(text, _, _)| text.as_str()).collect();
    let after: Vec<&str> = new.iter().map(|(text, _)| *text).collect();
    let mut out = form.mark().to_vec();
    for change in capture_diff_slices(Algorithm::Myers, &before, &after) {
        let kept = change.tag() == DiffTag::Equal;
        for (index, line) in change.new_range().enumerate() {
            let (content, ended) = new[line];
            let was = kept.then(|| &old[change.old_range().start + index]);
            let lost = |character| Unmappable {
                character,
                line: line + 1,
            };
            match was {
                // As it was, its end too.
                Some((_, end, raw)) if end.is_empty() != ended => out.extend_from_slice(raw),
                Some((_, end, raw)) => {
                    // Only the end changed: the bytes of the line stay.
                    let feed = encode_part(end, form.encoding).map_err(lost)?;
                    out.extend_from_slice(&raw[..raw.len() - feed.len()]);
                    if ended {
                        out.extend(encode_part(usual, form.encoding).map_err(lost)?);
                    }
                }
                None => {
                    out.extend(encode_part(content, form.encoding).map_err(lost)?);
                    if ended {
                        out.extend(encode_part(usual, form.encoding).map_err(lost)?);
                    }
                }
            }
        }
    }
    Ok(out)
}

/// `text` with a line end after its last line, when it has a text and no end there.
#[must_use]
pub fn with_final_newline(text: &str) -> Option<String> {
    let written = text.strip_prefix('\u{feff}').unwrap_or(text);
    (!written.is_empty() && !written.ends_with(['\n', '\r'])).then(|| format!("{text}\n"))
}

#[cfg(test)]
mod tests;
