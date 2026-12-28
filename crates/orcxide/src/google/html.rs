// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-html-text.ts
//   src/main/network/page-metadata/html-head-tags.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An HTML mail as plain text: block ends become line breaks, tags go, links keep their addresses.

use std::fmt::Write as _;

use super::text::decode_entities;

/// Room for a long signed confirmation link.
const MAX_ADDRESS: usize = 4096;

enum Token<'a> {
    Text(&'a str),
    Tag {
        name: String,
        end: bool,
        attributes: &'a str,
    },
    /// A comment or a declaration.
    Nothing,
}

/// Where the tag that starts at the head of `rest` closes. A quote opens a value only right after `=`, and only when
/// its closing quote follows.
fn tag_end(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let mut i = 1;
    let mut after_equals = false;
    while i < bytes.len() {
        match bytes[i] {
            b'>' => return Some(i),
            // No tag goes over the start of another.
            b'<' if bytes
                .get(i + 1)
                .is_some_and(|&n| n.is_ascii_alphabetic() || matches!(n, b'/' | b'!' | b'?')) =>
            {
                return None;
            }
            quote @ (b'"' | b'\'') if after_equals => {
                if let Some(close) = bytes[i + 1..].iter().position(|&b| b == quote) {
                    i += close + 1;
                }
                after_equals = false;
            }
            b'=' => after_equals = true,
            b if b.is_ascii_whitespace() => {}
            _ => after_equals = false,
        }
        i += 1;
    }
    None
}

fn markup(rest: &str) -> Option<(Token<'_>, usize)> {
    if let Some(comment) = rest.strip_prefix("<!--") {
        let length = comment.find("-->").map_or(rest.len(), |at| at + 7);
        return Some((Token::Nothing, length));
    }
    if rest.starts_with("<!") || rest.starts_with("<?") {
        let close = rest[2..].find(['<', '>'])? + 2;
        return rest[close..]
            .starts_with('>')
            .then_some((Token::Nothing, close + 1));
    }
    let end = rest.starts_with("</");
    let name_at = 1 + usize::from(end);
    if !rest[name_at..].starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let name_length =
        rest[name_at..].find(|c: char| c.is_whitespace() || matches!(c, '/' | '<' | '>'))?;
    let after = name_at + name_length;
    if rest[after..].starts_with('<') {
        return None;
    }
    let close = tag_end(rest)?;
    let tag = Token::Tag {
        name: rest[name_at..after].to_ascii_lowercase(),
        end,
        attributes: &rest[after..close],
    };
    Some((tag, close + 1))
}

fn attribute(text: &str, wanted: &str) -> Option<String> {
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() {
            return None;
        }
        // A leading `=` is part of the name, so `=href` is not `href`.
        let skip = usize::from(rest.starts_with('='));
        let length = rest[skip..]
            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '=' | '>'))
            .map_or(rest.len(), |at| at + skip);
        if length == 0 {
            rest = &rest[1..];
            continue;
        }
        let name = &rest[..length];
        rest = rest[length..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            if let Some(quote) = after.chars().next().filter(|&c| c == '"' || c == '\'') {
                let close = after[1..].find(quote)?;
                value = &after[1..=close];
                rest = &after[close + 2..];
            } else {
                let end = after
                    .find(|c: char| c.is_ascii_whitespace() || c == '>')
                    .unwrap_or(after.len());
                value = &after[..end];
                rest = &after[end..];
            }
        }
        if name.eq_ignore_ascii_case(wanted) {
            return Some(value.to_owned());
        }
    }
}

fn tokens(html: &str) -> Vec<Token<'_>> {
    let mut found = Vec::new();
    let (mut from, mut at) = (0, 0);
    while let Some(next) = html[at..].find('<') {
        at += next;
        match markup(&html[at..]) {
            Some((token, length)) => {
                found.push(Token::Text(&html[from..at]));
                found.push(token);
                at += length;
                from = at;
            }
            None => at += 1,
        }
    }
    found.push(Token::Text(&html[from..]));
    found
}

/// Where a link leads outside the message, written as a browser would ask for it, so that it cannot fake text around
/// it.
fn link_address(href: &str) -> Option<String> {
    let href = decode_entities(href).replace(['\t', '\n', '\r'], "");
    let href = href.trim();
    let lower = href.to_ascii_lowercase();
    let rest = ["https://", "http://", "mailto:"]
        .iter()
        .find_map(|scheme| lower.strip_prefix(scheme))?;
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        return None;
    }
    let mut out = String::new();
    for c in href.chars() {
        // Spaces, controls and characters that show nothing or turn the text around.
        let hidden = c.is_control()
            || c.is_whitespace()
            || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
        if hidden {
            let mut bytes = [0; 4];
            for byte in c.encode_utf8(&mut bytes).bytes() {
                let _ = write!(out, "%{byte:02X}");
            }
        } else {
            out.push(c);
        }
        if out.len() > MAX_ADDRESS {
            let cut = super::text::clip(&out, MAX_ADDRESS - 1);
            return Some(format!("{cut}…"));
        }
    }
    Some(out)
}

fn bare(address: &str) -> String {
    let lower = address.to_ascii_lowercase();
    let start = ["https://", "http://", "mailto:"]
        .iter()
        .find(|scheme| lower.starts_with(*scheme))
        .map_or(0, |scheme| scheme.len());
    let rest = &address[start..];
    rest.strip_suffix('/').unwrap_or(rest).to_owned()
}

/// `label (address)`; a label that shows no words, or is the address, stays alone.
fn linked(out: &mut String, label: &str, address: &str) {
    let words = label.trim_end();
    let plain = words.replace('\0', "");
    if words.is_empty() || bare(plain.trim()) == bare(address) {
        out.push_str(label);
        return;
    }
    out.push_str(words);
    out.push_str(" (");
    out.push_str(address);
    out.push(')');
    out.push_str(&label[words.len()..]);
}

/// The text of a picture that mail apps show without it; none for a tracking pixel.
fn picture(attributes: &str) -> Option<String> {
    let invisible = ["width", "height"].iter().any(|side| {
        attribute(attributes, side).is_some_and(|size| {
            matches!(
                size.trim().to_ascii_lowercase().as_str(),
                "0" | "1" | "0px" | "1px"
            )
        })
    });
    let words = attribute(attributes, "alt")?;
    let words = decode_entities(&words);
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    (!invisible && !words.is_empty()).then_some(words)
}

#[derive(Default)]
struct Writer {
    out: String,
    /// The text of the link that is open, and where it leads.
    link: Option<(String, String)>,
    /// The text of a picture came last, so that words right after it need a space.
    after_picture: bool,
}

impl Writer {
    const fn here(&mut self) -> &mut String {
        match &mut self.link {
            Some((text, _)) => text,
            None => &mut self.out,
        }
    }

    fn close_link(&mut self) {
        if let Some((label, href)) = self.link.take() {
            match link_address(&href) {
                Some(address) => linked(&mut self.out, &label, &address),
                None => self.out.push_str(&label),
            }
        }
    }

    /// End the line, unless nothing is on it.
    fn line(&mut self) {
        let shown = match &self.link {
            Some((text, _)) if !text.is_empty() => text,
            _ => &self.out,
        };
        if !shown.is_empty() && !shown.ends_with('\n') {
            self.here().push('\n');
        }
    }
}

const HIDDEN: [&str; 3] = ["script", "style", "head"];

/// The elements that a browser shows on lines of their own, without a blank line.
const OWN_LINE: [&str; 17] = [
    "address",
    "article",
    "aside",
    "caption",
    "center",
    "dd",
    "details",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "header",
    "main",
    "nav",
];

fn block(name: &str) -> bool {
    matches!(name, "p" | "div" | "li" | "tr" | "blockquote")
        || (name.len() == 2
            && name.starts_with('h')
            && matches!(&name[1..], "1" | "2" | "3" | "4" | "5" | "6"))
}

/// An HTML mail or file as plain text.
pub fn to_text(html: &str) -> String {
    let mut writer = Writer::default();
    let mut hidden: Option<String> = None;
    let mut pre = false;
    for token in tokens(html) {
        if let Some(until) = &hidden {
            if matches!(&token, Token::Tag { name, end: true, .. } if name == until) {
                hidden = None;
            }
            continue;
        }
        match token {
            Token::Nothing => {}
            Token::Text(text) => {
                let text = decode_entities(&text.replace("&nbsp;", " "));
                if !text.is_empty() {
                    let touches =
                        !text.starts_with(|c: char| c.is_whitespace() || ".,:;!?)".contains(c));
                    if writer.after_picture && touches {
                        writer.here().push(' ');
                    }
                    writer.after_picture = false;
                }
                if pre {
                    writer.here().push_str(&text);
                    continue;
                }
                // Outside `<pre>` a run of space in the source shows as one.
                for c in text.chars() {
                    let out = writer.here();
                    if !matches!(c, ' ' | '\t' | '\r' | '\n') {
                        out.push(c);
                    } else if !out.is_empty() && !out.ends_with([' ', '\n', '\0']) {
                        out.push(' ');
                    }
                }
            }
            Token::Tag {
                name,
                end,
                attributes,
            } => {
                let name = name.as_str();
                if !end && HIDDEN.contains(&name) {
                    // One with no end tag keeps its text.
                    let closing = format!("</{name}");
                    if html.to_ascii_lowercase().contains(&closing) {
                        hidden = Some(name.to_owned());
                    }
                    continue;
                }
                match name {
                    "a" => {
                        writer.close_link();
                        if !end {
                            let href = attribute(attributes, "href").unwrap_or_default();
                            writer.link = Some((String::new(), href));
                        }
                    }
                    "img" => {
                        if let Some(words) = picture(attributes) {
                            let out = writer.here();
                            if !out.is_empty() && !out.ends_with([' ', '\n', '(']) {
                                out.push(' ');
                            }
                            out.push_str(&words);
                            writer.after_picture = true;
                        }
                    }
                    "br" | "hr" => writer.here().push('\n'),
                    // A cell edge, spaced apart only between text that shows.
                    "td" | "th" => writer.here().push('\0'),
                    "li" if !end => {
                        writer.line();
                        writer.here().push_str("- ");
                    }
                    "pre" => {
                        writer.line();
                        pre = !end;
                    }
                    _ if block(name) && end => writer.here().push('\n'),
                    _ if block(name) || OWN_LINE.contains(&name) => writer.line(),
                    "section" | "summary" | "table" => writer.line(),
                    _ => {}
                }
            }
        }
    }
    writer.close_link();
    tidy(&writer.out)
}

/// One space between the text of cells; no space at the end of a line, and at most one blank line.
fn tidy(shown: &str) -> String {
    let mut spaced = String::with_capacity(shown.len());
    let mut edge = false;
    for c in shown.chars() {
        if c == '\0' {
            edge = true;
            continue;
        }
        if edge && !c.is_whitespace() && spaced.ends_with(|p: char| !p.is_whitespace()) {
            spaced.push(' ');
        }
        edge = false;
        spaced.push(c);
    }
    let mut out = String::with_capacity(spaced.len());
    let mut blank = 0;
    for line in spaced.split('\n') {
        let line = line.trim_end_matches([' ', '\t']);
        blank = if line.is_empty() { blank + 1 } else { 0 };
        if blank <= 1 {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::to_text;

    #[test]
    fn a_mail_of_html_reads_as_its_text_with_the_addresses_of_its_links() {
        let html = "<html><head><title>no</title></head><body><!-- <p>no</p> -->\
            <div>Hi  there,</div><p>See <a href=\"https://x.test/a?b=1&amp;c=2\">the plan</a>.</p>\
            <ul><li>one</li><li>two</li></ul><table><tr><td>A</td><td>B</td></tr></table>\
            <img alt='Logo' src=x><img alt=pixel width=1 src=y><style>p{}</style>\
            <a href=\"javascript:alert(1)\">bad</a> <a href=https://y.test/>y.test</a> 1 < 2 &euro;</body></html>";
        assert_eq!(
            to_text(html),
            "Hi there,\nSee the plan (https://x.test/a?b=1&c=2).\n- one\n- two\nA B\nLogo bad y.test 1 < 2 €"
        );
    }

    #[test]
    fn an_address_cannot_pose_as_text_of_its_own() {
        let said = to_text("<a href='https://x.test/ )\u{202e}('>go</a>");
        assert_eq!(said, "go (https://x.test/%20)%E2%80%AE()");
    }
}
