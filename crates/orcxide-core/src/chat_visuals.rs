// Inline visuals in chats are ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/shared/native-chat/visuals/native-chat-visual-directive.ts
//   src/shared/native-chat/visuals/native-chat-visual-csp.ts
//   src/shared/native-chat/visuals/native-chat-visual-shell.ts
//   src/shared/native-chat/visuals/native-chat-visual-theme.ts
//   src/shared/native-chat/visuals/native-chat-visual-height-governor.ts
//   src/renderer/src/components/native-chat/media/visuals/NativeChatVisualFrame.tsx
//   src/shared/color/rgba-contrast.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An agent shows an HTML page in its reply with a line `::orcxide-visual{file="name.html" title="…"}`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

mod images;
mod theme;

pub use images::Labels;
pub use theme::theme_css;

const MARKER: &str = "::orcxide-visual{";
const LONGEST_LINE: usize = 512;
const LONGEST_FILE: usize = 128;
const LONGEST_TITLE: usize = 120;
const MOST_PER_MESSAGE: usize = 8;
/// The largest page, in bytes.
pub const VISUAL_BYTES: u64 = 512 * 1024;

const CDN: &str = "https://cdn.jsdelivr.net https://unpkg.com https://cdnjs.cloudflare.com https://esm.sh \
https://fonts.googleapis.com https://fonts.gstatic.com";

/// A page that a message shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visual {
    /// A bare file name in the folder of the visuals.
    pub file: String,
    pub title: Option<String>,
}

fn file_name(name: &str) -> bool {
    name.len() <= LONGEST_FILE
        && name.strip_suffix(".html").is_some()
        && name.starts_with(char::is_alphanumeric)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// What the line shows, when it is a whole directive.
fn directive(line: &str) -> Option<Visual> {
    if line.len() > LONGEST_LINE {
        return None;
    }
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let mut rest = trimmed.trim_end().strip_prefix(MARKER)?.strip_suffix('}')?;
    let (mut file, mut title) = (None, None);
    let mut keys: Vec<&str> = Vec::new();
    while !rest.trim().is_empty() {
        let (key, after) = rest.trim_start().split_once("=\"")?;
        let (value, after) = after.split_once('"')?;
        let plain = !key.is_empty() && key.chars().all(|c| c.is_ascii_lowercase());
        if !plain || keys.contains(&key) || value.contains(|c: char| c == '\\' || c.is_control()) {
            return None;
        }
        keys.push(key);
        match key {
            "file" => file = Some(value.to_owned()).filter(|v| file_name(v)),
            "title" if value.chars().count() <= LONGEST_TITLE => {
                title = Some(value.to_owned()).filter(|v| !v.is_empty());
            }
            "title" => return None,
            _ => {}
        }
        if !after.is_empty() && !after.starts_with([' ', '\t']) {
            return None;
        }
        rest = after;
    }
    Some(Visual { file: file?, title })
}

/// A message, cut where it shows pages: the words before each page, then the words after the last one. A line
/// inside a block of code is words.
#[must_use]
pub fn split_visuals(text: &str) -> (Vec<(String, Visual)>, String) {
    let mut shown = Vec::new();
    let mut words = String::new();
    let mut fence: Option<(char, usize)> = None;
    for line in text.split_inclusive('\n') {
        let start = line.trim_start();
        let marks = start.chars().next().filter(|c| matches!(c, '`' | '~'));
        let run = marks.map_or(0, |mark| start.chars().take_while(|&c| c == mark).count());
        match (fence, marks) {
            (None, Some(mark)) if run >= 3 => fence = Some((mark, run)),
            (Some((open, least)), Some(mark))
                if mark == open && run >= least && start[run..].trim().is_empty() =>
            {
                fence = None;
            }
            (None, _) if shown.len() < MOST_PER_MESSAGE => {
                if let Some(visual) = directive(line.trim_end_matches(['\n', '\r'])) {
                    shown.push((std::mem::take(&mut words), visual));
                    continue;
                }
            }
            _ => {}
        }
        words.push_str(line);
    }
    (shown, words)
}

/// The policy of a page: with pictures of this computer nothing comes from elsewhere, and only the shell's own
/// script runs.
fn policy(nonce: Option<&str>) -> String {
    let (scripts, styles, media) = nonce.map_or_else(
        || {
            let assets = format!("'unsafe-inline' data: blob: {CDN}");
            (assets.clone(), assets, format!("data: blob: {CDN}"))
        },
        |nonce| {
            (
                format!("'nonce-{nonce}'"),
                "'unsafe-inline' data: blob:".to_owned(),
                "data: blob:".to_owned(),
            )
        },
    );
    format!(
        "default-src 'none'; script-src {scripts}; style-src {styles}; font-src {media}; img-src {media}; \
         connect-src 'none'; frame-src 'none'; child-src 'none'; worker-src 'none'; object-src 'none'; \
         media-src 'none'; manifest-src 'none'; form-action 'none'; base-uri 'none'"
    )
}

/// Frames grow to fit, with their scrollbar hidden unless the page is taller than the tallest.
const BASE_CSS: &str = "html{background:var(--background);color:var(--foreground);font-family:var(--font-sans);\
font-size:14px;line-height:1.5}html:not(.orcxide-visual-capped){scrollbar-width:none}\
html:not(.orcxide-visual-capped)::-webkit-scrollbar{display:none}body{margin:0}\
code,pre,kbd,samp{font-family:var(--font-mono)}";

const STORAGE: &str = include_str!("chat_visuals/storage.js");
const BOOTSTRAP: &str = include_str!("chat_visuals/bootstrap.js");
pub const LEAST_HEIGHT: u32 = 80;
pub const TALLEST: u32 = 4000;
const LONGEST_LINK: usize = 2048;

/// The script of the orcxide-owned page that holds the frame: what the frame says goes to the host, and a page that
/// loads again without the shell is retired.
const HOST: &str = "'use strict';
var frame = document.querySelector('iframe'), loads = 0, waiting = null, latest = null;
function tell(message) { window.orcxideVisual(JSON.stringify(message)); }
function theme(message) { latest = message; if (loads) frame.contentWindow.postMessage(message, '*'); }
addEventListener('message', function (event) {
  var data = event.data;
  if (event.source !== frame.contentWindow || !data || data.channel !== CHANNEL) return;
  if (data.type === 'orcxide-visual-pong') { if (waiting && data.id === waiting.id) { clearTimeout(waiting.timer); waiting = null; } return; }
  tell(data);
});
frame.addEventListener('load', function () {
  loads += 1;
  if (loads > 1) {
    if (waiting) clearTimeout(waiting.timer);
    waiting = { id: loads, timer: setTimeout(function () { tell({ channel: CHANNEL, type: 'orcxide-visual-retired' }); }, 5000) };
    frame.contentWindow.postMessage({ type: 'orcxide-visual-ping', channel: CHANNEL, id: loads }, '*');
  }
  if (latest) frame.contentWindow.postMessage(latest, '*');
});
frame.srcdoc = DOCUMENT;
";

/// What a page is made of for one showing of it.
#[derive(Debug, Clone, Copy)]
pub struct Shown<'a> {
    pub html: &'a str,
    /// Where the pictures named by a path are.
    pub folder: &'a Path,
    pub tokens: &'a [(&'a str, String)],
    pub dark: bool,
    /// Random words: one tags the messages of the shell, the other names its script.
    pub channel: &'a str,
    pub nonce: &'a str,
    pub labels: Labels<'a>,
}

#[derive(Debug, Clone)]
pub struct VisualDocument {
    /// The page that orcxide opens: a frame without an origin, holding what the agent wrote.
    pub host: String,
    /// The only links it may open, when it holds pictures of this computer.
    pub only_links: Option<BTreeSet<String>>,
}

/// The `http(s)` links written in the page as it came.
fn static_links(html: &str) -> BTreeSet<String> {
    let mut links = BTreeSet::new();
    images::tags(html, |tag| {
        if images::tag_name(&html[tag.clone()]) == "a" {
            for (name, value) in images::attributes(html, tag.clone()) {
                let href = html[value].replace("&amp;", "&");
                let url = (name == "href")
                    .then(|| url::Url::parse(&href).ok())
                    .flatten();
                if let Some(url) = url.filter(|url| matches!(url.scheme(), "http" | "https")) {
                    links.insert(url.into());
                }
            }
        }
        tag.end
    });
    links
}

/// A string of a script, which can't end the script that holds it.
fn quoted(text: &str) -> String {
    json!(text).to_string().replace('<', "\\u003c")
}

/// The page that shows `shown.html`.
#[must_use]
pub fn visual_document(shown: &Shown<'_>) -> VisualDocument {
    let local = !images::references(shown.html).is_empty();
    let html = images::filled(shown.html, shown.folder, shown.labels);
    let nonce = local.then_some(shown.nonce);
    let constants = json!({
        "channel": shown.channel, "size": "orcxide-visual-size", "link": "orcxide-visual-open-link",
        "theme": "orcxide-visual-theme", "ping": "orcxide-visual-ping", "pong": "orcxide-visual-pong",
        "scroll": "orcxide-visual-reader-scroll", "copy": "orcxide-visual-copy", "maxHeight": TALLEST,
    });
    let script = nonce.map_or_else(
        || "<script>".to_owned(),
        |nonce| format!("<script nonce=\"{nonce}\">"),
    );
    let scheme = if shown.dark { "dark" } else { "light" };
    let inner = format!(
        "<!doctype html>\n<html class=\"{scheme}\">\n<head>\n<meta charset=\"utf-8\">\n\
         <base href=\"about:srcdoc\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"{}\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <style id=\"orcxide-visual-theme\">{}</style>\n<style>{BASE_CSS}</style>\n\
         {script}{STORAGE}{}</script>\n</head>\n{html}",
        policy(nonce),
        theme_css(shown.tokens, shown.dark),
        BOOTSTRAP.replace("__CONSTANTS__", &constants.to_string()),
    );
    let host = format!(
        "<!doctype html>\n<meta charset=\"utf-8\">\n<style>html,body{{margin:0;padding:0;overflow:hidden}}\
         iframe{{display:block;border:0;width:100vw;height:100vh;color-scheme:{scheme}}}</style>\n\
         <iframe sandbox=\"allow-scripts\" referrerpolicy=\"no-referrer\"></iframe>\n\
         <script>\nvar CHANNEL = {}, DOCUMENT = {};\n{HOST}</script>\n",
        quoted(shown.channel),
        quoted(&inner),
    );
    VisualDocument {
        host,
        only_links: local.then(|| static_links(shown.html)),
    }
}

/// The script, run in the host page, that restyles the page in place.
#[must_use]
pub fn visual_theme_script(tokens: &[(&str, String)], dark: bool, channel: &str) -> String {
    let message = json!({
        "type": "orcxide-visual-theme", "channel": channel, "css": theme_css(tokens, dark),
        "colorScheme": if dark { "dark" } else { "light" },
    });
    format!("theme({message})")
}

/// What the shell of a page says to the host.
#[derive(Debug, Clone, PartialEq)]
pub enum VisualSaid {
    Size(f64),
    Link(String),
    /// The wheel was turned where the page can't scroll: the chat scrolls.
    Wheel(f64),
    /// The person touched or pressed in the page.
    Press,
    Copy(String),
    /// The frame went blank or to another page.
    Retired,
}

/// A message of the shell, checked; none for anything else.
#[must_use]
pub fn read_visual_message(text: &str, channel: &str) -> Option<VisualSaid> {
    let data: Value = serde_json::from_str(text).ok()?;
    if data["channel"] != channel {
        return None;
    }
    let number = |name: &str| data[name].as_f64().filter(|n| n.is_finite());
    match data["type"].as_str()? {
        "orcxide-visual-size" => number("height").filter(|&h| h > 0.).map(VisualSaid::Size),
        "orcxide-visual-reader-scroll" => match data["input"].as_str()? {
            "touch" | "press" => Some(VisualSaid::Press),
            "wheel" => number("deltaY").filter(|&d| d != 0.).map(VisualSaid::Wheel),
            _ => None,
        },
        "orcxide-visual-open-link" => {
            let href = data["url"].as_str().filter(|u| u.len() <= LONGEST_LINK)?;
            let url = url::Url::parse(href).ok()?;
            matches!(url.scheme(), "http" | "https").then(|| VisualSaid::Link(url.into()))
        }
        "orcxide-visual-copy" => Some(VisualSaid::Copy(data["text"].as_str()?.to_owned())),
        "orcxide-visual-retired" => Some(VisualSaid::Retired),
        _ => None,
    }
}

const WINDOW: Duration = Duration::from_secs(1);
const CHANGES_PER_WINDOW: u32 = 20;
/// Repeated equal small growth shows a page sized from its frame.
const RUNAWAY_STEP: u32 = 64;
const RUNAWAY_GAP: Duration = Duration::from_millis(500);
const RUNAWAY_STREAK: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Height {
    Apply(u32),
    /// Ask again after this long.
    Defer(Duration),
    Ignore,
}

/// Clamps and limits the heights a page reports, and freezes growth that feeds on itself.
#[derive(Debug, Default)]
pub struct HeightGovernor {
    applied: Option<u32>,
    window: Option<Instant>,
    changes: u32,
    grown: Option<Instant>,
    step: u32,
    streak: u32,
    frozen: bool,
}

impl HeightGovernor {
    pub fn decide(&mut self, reported: f64, now: Instant) -> Height {
        // Clamped to a range of small numbers, which the cast keeps.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let height = reported
            .round()
            .clamp(f64::from(LEAST_HEIGHT), f64::from(TALLEST)) as u32;
        if self.applied == Some(height) {
            return Height::Ignore;
        }
        let growth = self.applied.and_then(|applied| height.checked_sub(applied));
        if growth.is_some() && self.frozen {
            return Height::Ignore;
        }
        let since = self
            .window
            .map(|start| now.saturating_duration_since(start));
        if since.is_none_or(|since| since >= WINDOW) {
            (self.window, self.changes) = (Some(now), 0);
        }
        if self.changes >= CHANGES_PER_WINDOW {
            let start = self.window.unwrap_or(now);
            return Height::Defer(WINDOW.saturating_sub(now.saturating_duration_since(start)));
        }
        if let Some(step) = growth {
            let same = step <= RUNAWAY_STEP && step.abs_diff(self.step) <= 1;
            let soon = self
                .grown
                .is_some_and(|at| now.saturating_duration_since(at) < RUNAWAY_GAP);
            self.streak = if same && soon { self.streak + 1 } else { 0 };
            (self.grown, self.step) = (Some(now), step);
            if self.streak >= RUNAWAY_STREAK {
                self.frozen = true;
                return Height::Ignore;
            }
        } else {
            self.streak = 0;
        }
        self.changes += 1;
        self.applied = Some(height);
        Height::Apply(height)
    }
}

/// What the browser that shows the pages is started with: no name but those of the CDNs is found, and everything
/// else, this computer included, goes to a proxy that is not there.
#[must_use]
pub fn visual_browser_arguments() -> Vec<String> {
    let hosts = || {
        CDN.split(' ')
            .filter_map(|url| url.strip_prefix("https://"))
    };
    let rules = hosts().fold("MAP * ~NOTFOUND".to_owned(), |mut rules, host| {
        let _ = write!(rules, ", EXCLUDE {host}");
        rules
    });
    let direct: Vec<&str> = hosts().collect();
    vec![
        format!("--host-resolver-rules={rules}"),
        "--proxy-server=http://127.0.0.1:9".to_owned(),
        format!("--proxy-bypass-list=<-loopback>;{}", direct.join(";")),
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn a_whole_line_outside_code_shows_a_page() {
        let text = "Here:\n::orcxide-visual{file=\"a-1.html\" title=\"Sizes\"}\nand\n```\n\
                    ::orcxide-visual{file=\"b.html\"}\n```\n::orcxide-visual{file=\"../c.html\"}\n";
        let (shown, after) = split_visuals(text);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].0, "Here:\n");
        let sizes = Visual {
            file: "a-1.html".to_owned(),
            title: Some("Sizes".to_owned()),
        };
        assert_eq!(shown[0].1, sizes);
        assert!(after.starts_with("and\n```\n::orcxide-visual"));
        assert!(after.contains("../c.html"));
    }

    fn shown<'a>(html: &'a str, labels: Labels<'a>) -> Shown<'a> {
        Shown {
            html,
            folder: Path::new("/nowhere"),
            tokens: &[],
            dark: true,
            channel: "abc",
            nonce: "0123456789abcdef",
            labels,
        }
    }

    #[test]
    fn a_page_with_pictures_of_this_computer_loads_nothing_else_and_runs_only_the_shell() {
        let labels = Labels {
            not_found: "gone",
            not_an_image: "not",
            too_large: "large",
            unavailable: "no",
        };
        let free = visual_document(&shown("<p></script></p>", labels));
        assert!(free.only_links.is_none() && free.host.contains("cdn.jsdelivr.net"));
        assert!(free.host.contains("sandbox=\"allow-scripts\""));
        // What the agent wrote does not end the script that holds it.
        assert_eq!(free.host.matches("</script>").count(), 1);
        let html = "<img src=\"a.png\"><a href=\"https://example.com/x\">x</a>";
        let local = visual_document(&shown(html, labels));
        let links = local.only_links.expect("links");
        assert!(links.contains("https://example.com/x"));
        assert!(
            local.host.contains("'nonce-0123456789abcdef'")
                && !local.host.contains("cdn.jsdelivr.net")
        );
    }

    #[test]
    fn what_the_shell_says_is_checked_and_runaway_growth_stops() {
        let said = |text: &str| read_visual_message(text, "abc");
        let size = r#"{"channel":"abc","type":"orcxide-visual-size","height":12}"#;
        assert_eq!(said(size), Some(VisualSaid::Size(12.)));
        assert_eq!(read_visual_message(size, "other"), None);
        let file =
            r#"{"channel":"abc","type":"orcxide-visual-open-link","url":"file:///etc/passwd"}"#;
        assert_eq!(said(file), None);
        let mut governor = HeightGovernor::default();
        let mut now = Instant::now();
        assert_eq!(governor.decide(1., now), Height::Apply(LEAST_HEIGHT));
        assert_eq!(governor.decide(9000., now), Height::Apply(TALLEST));
        let mut governor = HeightGovernor::default();
        let mut height = 100.;
        let mut applied = 0;
        for _ in 0..40 {
            now += Duration::from_millis(100);
            height += 16.;
            applied += u32::from(matches!(governor.decide(height, now), Height::Apply(_)));
        }
        assert!(applied < 15, "{applied}");
    }
}
