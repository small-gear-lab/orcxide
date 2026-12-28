// Inline visuals in chats are ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/shared/native-chat/visuals/native-chat-visual-directive.ts
//   src/shared/native-chat/visuals/native-chat-visual-csp.ts
//   src/shared/native-chat/visuals/native-chat-visual-shell.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An agent shows an HTML page in its reply with a line `::orcxide-visual{file="name.html" title="…"}`.

use std::fmt::Write as _;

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

/// Whether the page names a picture of this computer: then nothing may come from elsewhere, and no script runs.
fn names_local_files(html: &str) -> bool {
    ["src=\"", "src='", "url(\"", "url('", "url("]
        .iter()
        .flat_map(|start| html.match_indices(start).map(|(at, s)| at + s.len()))
        .any(|at| {
            let value = html[at..].trim_start_matches(['"', '\'']);
            let elsewhere = ["http:", "https:", "data:", "blob:", "#", "//"];
            !value.is_empty() && !elsewhere.iter().any(|p| value.starts_with(p))
        })
}

/// The document that is drawn for the page `html` of the folder `folder`, with the colors of the window.
#[must_use]
pub fn visual_document(html: &str, folder: &str, tokens: &[(&str, String)], dark: bool) -> String {
    let local = names_local_files(html);
    let (scripts, styles, media) = if local {
        (
            "'none'".to_owned(),
            "'unsafe-inline' data: blob:".to_owned(),
            "data: blob: file:".to_owned(),
        )
    } else {
        let assets = format!("'unsafe-inline' data: blob: {CDN}");
        (assets.clone(), assets, format!("data: blob: {CDN}"))
    };
    let csp = format!(
        "default-src 'none'; script-src {scripts}; style-src {styles}; font-src {media}; img-src {media}; \
         connect-src 'none'; frame-src 'none'; child-src 'none'; worker-src 'none'; object-src 'none'; \
         media-src 'none'; manifest-src 'none'; form-action 'none'"
    );
    let scheme = if dark { "dark" } else { "light" };
    let mut theme = format!(":root{{color-scheme:{scheme};");
    for (name, value) in tokens {
        let _ = write!(theme, "{name}:{value};");
    }
    theme.push('}');
    let base: String = folder
        .bytes()
        .fold(String::from("file://"), |mut base, byte| {
            if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
                base.push(char::from(byte));
            } else {
                let _ = write!(base, "%{byte:02X}");
            }
            base
        });
    format!(
        "<!doctype html>\n<html class=\"{scheme}\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">\n<base href=\"{base}/\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<style>{theme}</style>\n\
         <style>html{{background:var(--background);color:var(--foreground);font-family:var(--font-sans);\
         font-size:14px;line-height:1.5}}body{{margin:0}}code,pre,kbd,samp{{font-family:var(--font-mono)}}</style>\n\
         </head>\n{html}"
    )
}

/// The hosts a page may load from, as a rule for the browser that draws it: every other name is not found.
#[must_use]
pub fn visual_host_rules() -> String {
    let allowed = CDN
        .split(' ')
        .filter_map(|url| url.strip_prefix("https://"));
    allowed.fold("MAP * ~NOTFOUND".to_owned(), |mut rules, host| {
        let _ = write!(rules, ", EXCLUDE {host}");
        rules
    })
}

/// A picture of a page without what is empty below it, from `minimum` rows high.
#[must_use]
pub fn cut_below(png: &[u8], minimum: u32) -> Option<Vec<u8>> {
    let picture = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?;
    let rgba = picture.to_rgba8();
    let (width, height) = rgba.dimensions();
    let ground = *rgba.get_pixel_checked(0, height.checked_sub(1)?)?;
    let last = (0..height)
        .rev()
        .find(|&row| (0..width).any(|column| *rgba.get_pixel(column, row) != ground));
    let tall = last.map_or(0, |row| row + 1).max(minimum).min(height);
    let mut cut = std::io::Cursor::new(Vec::new());
    picture
        .crop_imm(0, 0, width, tall)
        .write_to(&mut cut, image::ImageFormat::Png)
        .ok()?;
    Some(cut.into_inner())
}

#[cfg(test)]
mod tests {
    use super::{Visual, split_visuals, visual_document};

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

    #[test]
    fn a_page_with_pictures_of_this_computer_loads_nothing_else_and_runs_nothing() {
        let made = visual_document("<p>x</p>", "/a b", &[("--background", "#000".into())], true);
        assert!(made.contains("script-src 'unsafe-inline'") && made.contains("cdn.jsdelivr.net"));
        assert!(made.contains("--background:#000;") && made.contains("file:///a%20b/"));
        let local = visual_document("<img src=\"shot.png\">", "/a", &[], false);
        assert!(local.contains("script-src 'none'") && !local.contains("cdn.jsdelivr.net"));
    }
}
