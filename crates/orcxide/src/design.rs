//! Design mode: an element picked from a page, as it is told to an agent.
//!
//! The fields, their limits and the texts are ported from Orca (<https://github.com/stablyai/orca>) at commit
//! f1b33602821c: `src/shared/browser/element-grab/browser-grab-types.ts`,
//! `src/shared/browser/annotations/browser-element-clipboard.ts` and
//! `src/shared/browser/annotations/browser-annotation-output.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

pub mod markup;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use serde::Deserialize;

use crate::github::item::clean;

/// The script of the page that describes the element at a point, as a function of `x`, `y` and the steps from there
/// to a parent (`u`), a child (`d`) or a sibling (`l`, `r`).
pub const GRAB: &str = include_str!("design/grab.js");

/// The script that draws the outlines and numbers over the page.
pub const LAYER: &str = include_str!("design/layer.js");

/// As many elements as one selection holds, as in Orca.
pub const SELECTED: usize = 32;

/// A picture of an element larger than this is left out.
pub const PICTURE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Page {
    pub sanitized_url: String,
    pub title: String,
    pub viewport_width: f64,
    pub viewport_height: f64,
    pub scroll_x: f64,
    pub scroll_y: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Accessibility {
    pub role: Option<String>,
    pub accessible_name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Element {
    pub tag_name: String,
    pub selector: String,
    #[serde(rename = "elementPath")]
    pub path: String,
    pub full_path: String,
    pub css_classes: String,
    pub nearby_elements: Vec<String>,
    pub selected_text: Option<String>,
    pub react_components: Option<String>,
    pub source_file: Option<String>,
    pub text_snippet: String,
    pub html_snippet: String,
    pub accessibility: Accessibility,
    pub rect_viewport: Area,
    pub rect_page: Area,
    pub computed_styles: BTreeMap<String, String>,
}

/// What was picked. The page says it, so it is taken for no more than text.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Picked {
    pub page: Page,
    pub target: Element,
    pub nearby_text: Vec<String>,
    pub ancestor_path: Vec<String>,
}

/// No control characters, which a terminal would act on, and no more than `most` characters.
fn bounded(text: &mut String, most: usize) {
    let cleaned = clean(text);
    *text = match cleaned.char_indices().nth(most) {
        Some((end, _)) => format!("{} (truncated)", &cleaned[..end]),
        None => cleaned,
    };
}

impl Picked {
    /// What the script gave, held to the limits of Orca whatever the page made of the script.
    pub fn read(json: &str) -> Option<Self> {
        let mut picked: Self = serde_json::from_str(json).ok()?;
        bounded(&mut picked.page.sanitized_url, 2000);
        bounded(&mut picked.page.title, 500);
        let target = &mut picked.target;
        bounded(&mut target.tag_name, 100);
        bounded(&mut target.selector, 700);
        bounded(&mut target.path, 900);
        bounded(&mut target.full_path, 900);
        bounded(&mut target.css_classes, 500);
        bounded(&mut target.text_snippet, 200);
        bounded(&mut target.html_snippet, 4096);
        for (text, most) in [
            (&mut target.selected_text, 500),
            (&mut target.react_components, 500),
            (&mut target.source_file, 500),
            (&mut target.accessibility.role, 100),
            (&mut target.accessibility.accessible_name, 500),
        ] {
            if let Some(text) = text {
                bounded(text, most);
            }
        }
        target.nearby_elements.truncate(6);
        target
            .computed_styles
            .values_mut()
            .for_each(|value| bounded(value, 200));
        picked.nearby_text.truncate(10);
        picked.ancestor_path.truncate(10);
        for text in target
            .nearby_elements
            .iter_mut()
            .chain(&mut picked.nearby_text)
            .chain(&mut picked.ancestor_path)
        {
            bounded(text, 200);
        }
        Some(picked)
    }

    /// What the element is called in the window.
    pub fn label(&self) -> String {
        let target = &self.target;
        let name = target.accessibility.accessible_name.as_deref();
        let name = name
            .filter(|name| !name.is_empty())
            .unwrap_or(&target.text_snippet);
        let name: String = name.replace('\n', " ").chars().take(60).collect();
        if name.is_empty() {
            target.tag_name.clone()
        } else {
            format!("{} \"{name}\"", target.tag_name)
        }
    }

    /// Which element it is, whatever it looks like: of its page, of its frame, by its selector.
    pub fn key(&self) -> (&str, &str, &str) {
        let frames = self.target.full_path.rsplit_once(" \u{2192} ");
        let frames = frames.map_or("", |(frames, _)| frames);
        (&self.page.sanitized_url, frames, &self.target.selector)
    }

    /// What the outline over the element says.
    pub fn outline_label(&self) -> String {
        let target = &self.target;
        let mut parts = vec![target.tag_name.clone()];
        let role = target.accessibility.role.as_deref();
        if let Some(role) = role.filter(|role| *role != target.tag_name) {
            parts.push(format!("role={role}"));
        }
        if !target.text_snippet.is_empty() {
            parts.push(format!("\"{}\"", compact(&target.text_snippet, 40)));
        }
        let area = target.rect_viewport;
        parts.push(format!("{}x{}", area.width.round(), area.height.round()));
        parts.join("  ")
    }

    /// What the chip of a chosen element says, after its tag.
    pub fn chip_label(&self) -> String {
        let target = &self.target;
        let name = target.accessibility.accessible_name.as_deref();
        let name = name.filter(|name| !name.is_empty()).unwrap_or_else(|| {
            if target.text_snippet.is_empty() {
                &target.selector
            } else {
                &target.text_snippet
            }
        });
        compact(name, 32)
    }

    /// The style named `name`, when it says something.
    pub(crate) fn style(&self, name: &str, absent: &str) -> Option<&str> {
        let value = self.target.computed_styles.get(name)?.as_str();
        (!value.is_empty() && value != absent).then_some(value)
    }

    /// As Orca copies an element: "Copy Contents".
    pub fn contents(&self) -> String {
        let target = &self.target;
        let mut out = format!(
            "Attached browser context from {}\n\nSelected element:\n{}\n",
            self.page.sanitized_url, target.tag_name
        );
        if let Some(name) = target.accessibility.accessible_name.as_deref() {
            let _ = writeln!(out, "Accessible name: \"{name}\"");
        }
        if let Some(role) = target.accessibility.role.as_deref() {
            let _ = writeln!(out, "Role: {role}");
        }
        let _ = writeln!(out, "Selector: {}", target.selector);
        if let Some(source) = &target.source_file {
            let _ = writeln!(out, "Source: {source}");
        }
        if let Some(react) = &target.react_components {
            let _ = writeln!(out, "React: {react}");
        }
        let area = target.rect_viewport;
        let _ = writeln!(
            out,
            "Dimensions: {}x{}\n",
            area.width.round(),
            area.height.round()
        );
        if !target.text_snippet.is_empty() {
            let _ = writeln!(out, "Text content:\n{}\n", target.text_snippet);
        }
        if !self.nearby_text.is_empty() {
            out.push_str("Nearby context:\n");
            for text in &self.nearby_text {
                let _ = writeln!(out, "- {text}");
            }
            out.push('\n');
        }
        let styles: Vec<String> = [
            ("display", "display", "inline"),
            ("position", "position", "static"),
            ("font-size", "fontSize", ""),
            ("color", "color", ""),
            ("background", "backgroundColor", "rgba(0, 0, 0, 0)"),
        ]
        .into_iter()
        .filter_map(|(shown, name, absent)| {
            Some(format!("  {shown}: {}", self.style(name, absent)?))
        })
        .collect();
        if !styles.is_empty() {
            let _ = writeln!(out, "Computed styles:\n{}\n", styles.join("\n"));
        }
        if !target.html_snippet.is_empty() {
            let _ = writeln!(out, "HTML:\n{}\n", target.html_snippet);
        }
        if !self.ancestor_path.is_empty() {
            let _ = writeln!(out, "Ancestor path: {}", self.ancestor_path.join(" > "));
        }
        if !target.full_path.is_empty() {
            let _ = writeln!(out, "Full DOM path: {}", target.full_path);
        }
        out.truncate(out.trim_end().len());
        out
    }
}

/// How many annotations of one page are kept at once.
pub const NOTES_PER_PAGE: usize = 20;

/// The longest comment of an annotation.
pub const COMMENT: usize = 2000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Intent {
    #[default]
    Change,
    Question,
}

impl Intent {
    /// The word the agent is told.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Change => "change",
            Self::Question => "question",
        }
    }
}

/// Text on one line, no longer than `most`.
fn compact(text: &str, most: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let text = words.join(" ");
    if text.chars().count() <= most {
        return text;
    }
    let cut: String = text.chars().take(most - 3).collect();
    format!("{cut}...")
}

/// One or several elements, as Orca copies them.
pub fn contents_of(picked: &[Picked]) -> String {
    let first = match picked {
        [] => return String::new(),
        [one] => return one.contents(),
        [first, ..] => first,
    };
    let url = &first.page.sanitized_url;
    let mut out = format!(
        "Attached browser context ({} elements) from {url}\n\n",
        picked.len()
    );
    for (at, one) in picked.iter().enumerate() {
        let target = &one.target;
        let name = target.accessibility.accessible_name.as_deref();
        let name = name.filter(|name| !name.is_empty()).or_else(|| {
            let text = target.text_snippet.as_str();
            (!text.is_empty()).then_some(text)
        });
        let name = name.map_or_else(String::new, |name| format!(" \"{}\"", compact(name, 60)));
        let _ = writeln!(out, "[{}] <{}>{name}", at + 1, target.tag_name);
        if one.page.sanitized_url != *url {
            let _ = writeln!(out, "- URL: {}", one.page.sanitized_url);
        }
        if let Some(role) = &target.accessibility.role {
            let _ = writeln!(out, "- Role: {role}");
        }
        let _ = writeln!(out, "- Selector: {}", target.selector);
        if let Some(source) = &target.source_file {
            let _ = writeln!(out, "- Source: {source}");
        }
        if let Some(react) = &target.react_components {
            let _ = writeln!(out, "- React: {react}");
        }
        let area = target.rect_viewport;
        let (width, height) = (area.width.round(), area.height.round());
        let _ = writeln!(out, "- Dimensions: {width}x{height}");
        if !target.text_snippet.is_empty() {
            let text = compact(&target.text_snippet, 160);
            let _ = writeln!(out, "- Text: \"{text}\"");
        }
        let styles: Vec<String> = [
            ("display", "display", "inline"),
            ("position", "position", "static"),
            ("font-size", "fontSize", ""),
            ("color", "color", ""),
            ("background", "backgroundColor", "rgba(0, 0, 0, 0)"),
        ]
        .into_iter()
        .filter_map(|(shown, name, absent)| Some(format!("{shown}: {}", one.style(name, absent)?)))
        .collect();
        if !styles.is_empty() {
            let _ = writeln!(out, "- Styles: {}", styles.join("; "));
        }
        if !target.html_snippet.is_empty() {
            let _ = writeln!(out, "- HTML: {}", compact(&target.html_snippet, 400));
        }
        if !one.ancestor_path.is_empty() {
            let _ = writeln!(out, "- Ancestor path: {}", one.ancestor_path.join(" > "));
        }
        out.push('\n');
    }
    out.truncate(out.trim_end().len());
    out
}

/// What the user says about an element.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub picked: Picked,
    /// Those selected with it, which the comment is about too.
    pub more: Vec<Picked>,
    pub comment: String,
    pub intent: Intent,
    /// Pictures the agent is to open.
    pub images: Vec<PathBuf>,
}

/// Page-controlled text on one line.
fn inline(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().take(2048).collect()
}

fn longest_backticks(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// Code of one line, whatever backticks it has.
fn code(text: &str) -> String {
    let marker = "`".repeat(longest_backticks(text) + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{marker}{pad}{text}{pad}{marker}")
}

/// The path and query of a page, which names it in a heading.
fn heading(url: &str) -> String {
    match url.split_once("://") {
        Some((_, rest)) => rest
            .find('/')
            .map_or_else(|| "/".to_owned(), |at| rest[at..].to_owned()),
        None if url.is_empty() => "current page".to_owned(),
        None => url.to_owned(),
    }
}

/// What helps to find a fault of layout, which is left out unless asked for.
fn details(picked: &Picked, out: &mut Vec<String>) {
    let target = &picked.target;
    if !target.path.is_empty() {
        out.push(format!("**Location:** {}", code(&target.path)));
    }
    if let Some(react) = &target.react_components {
        out.push(format!("**React:** {}", inline(react)));
    }
    let area = target.rect_viewport;
    out.push(format!(
        "**Bounds:** x={}, y={}, {}x{}",
        area.x.round(),
        area.y.round(),
        area.width.round(),
        area.height.round()
    ));
    if !target.css_classes.is_empty() {
        out.push(format!("**Classes:** {}", code(&target.css_classes)));
    }
    for (title, list) in [
        ("**Nearby text:**", &picked.nearby_text),
        ("**Nearby elements:**", &target.nearby_elements),
    ] {
        if !list.is_empty() {
            out.push(title.to_owned());
            out.extend(list.iter().map(|text| format!("- {}", inline(text))));
        }
    }
    let styles: Vec<String> = [
        ("display", "display", "inline"),
        ("position", "position", "static"),
        ("width", "width", ""),
        ("height", "height", ""),
        ("margin", "margin", ""),
        ("padding", "padding", ""),
        ("color", "color", ""),
        ("background", "backgroundColor", "rgba(0, 0, 0, 0)"),
        ("border", "border", ""),
        ("border-radius", "borderRadius", ""),
        ("font-family", "fontFamily", ""),
        ("font-size", "fontSize", ""),
        ("font-weight", "fontWeight", ""),
        ("line-height", "lineHeight", ""),
        ("text-align", "textAlign", ""),
        ("z-index", "zIndex", ""),
    ]
    .into_iter()
    .filter_map(|(shown, name, absent)| {
        let value = picked.style(name, absent)?;
        (value != "auto" && value != "normal").then(|| format!("- {shown}: {value}"))
    })
    .collect();
    if !styles.is_empty() {
        out.push("**Computed styles:**".to_owned());
        out.extend(styles);
    }
    if !target.full_path.is_empty() {
        out.push(format!("**Full DOM path:** {}", code(&target.full_path)));
    }
    if !target.html_snippet.is_empty() {
        let marker = "`".repeat(longest_backticks(&target.html_snippet).max(2) + 1);
        out.push("**HTML:**".to_owned());
        out.push(format!("{marker}html\n{}\n{marker}", target.html_snippet));
    }
}

/// What the heading of an annotation calls an element.
fn element_label(picked: &Picked) -> String {
    let target = &picked.target;
    let name = target.accessibility.accessible_name.as_deref();
    let label = match name.filter(|name| !name.is_empty()) {
        Some(name) => format!("{} \"{}\"", target.tag_name, inline(name)),
        None if target.text_snippet.is_empty() => target.tag_name.clone(),
        None => {
            let text: String = inline(&target.text_snippet).chars().take(60).collect();
            format!("{} \"{text}\"", target.tag_name)
        }
    };
    let react = target.react_components.as_deref();
    react.map_or_else(|| label.clone(), |r| format!("{} {label}", inline(r)))
}

/// The one element of an annotation.
fn element(picked: &Picked, with_details: bool, out: &mut Vec<String>) {
    let target = &picked.target;
    out.push(format!("**Selector:** {}", code(&target.selector)));
    if let Some(source) = &target.source_file {
        out.push(format!("**Source:** {}", inline(source)));
    }
    if let Some(selected) = &target.selected_text {
        out.push(format!("**Selected text:** \"{}\"", inline(selected)));
    } else if !target.text_snippet.is_empty() {
        out.push(format!("**Text:** \"{}\"", inline(&target.text_snippet)));
    }
    if with_details {
        details(picked, out);
    }
}

fn note(at: usize, note: &Note, with_details: bool, out: &mut Vec<String>) {
    let intent = format!("**Intent:** {}", note.intent.word());
    if note.more.is_empty() {
        out.push(format!("### {}. {}", at + 1, element_label(&note.picked)));
        out.push(intent);
        element(&note.picked, with_details, out);
    } else {
        let count = note.more.len() + 1;
        out.push(format!("### {}. {count} selected elements", at + 1));
        out.push(intent);
        out.push("**Elements:**".to_owned());
        let all = std::iter::once(&note.picked).chain(&note.more);
        for (item, picked) in all.enumerate() {
            let target = &picked.target;
            let mut said = vec![format!("Selector: {}", code(&target.selector))];
            if let Some(source) = &target.source_file {
                said.push(format!("Source: {}", inline(source)));
            }
            if let Some(selected) = &target.selected_text {
                said.push(format!("Selected text: \"{}\"", inline(selected)));
            } else if !target.text_snippet.is_empty() {
                said.push(format!("Text: \"{}\"", inline(&target.text_snippet)));
            }
            let label = element_label(picked);
            out.push(format!(
                "- **[{}]** {label} — {}",
                item + 1,
                said.join(" | ")
            ));
            if with_details {
                details(picked, out);
            }
        }
    }
    out.push(format!("**Feedback:** {}", inline(&note.comment)));
    if !note.images.is_empty() {
        out.push("**Images (open these files):**".to_owned());
        let images = note.images.iter();
        out.extend(images.map(|image| format!("- {}", code(&image.display().to_string()))));
    }
    out.push(String::new());
}

/// The annotations of one tab, as Orca tells them to an agent; `tab` is named with the details.
pub fn feedback(notes: &[Note], with_details: bool, tab: &str) -> String {
    // The pages the tab showed, in the order they were first annotated.
    let mut pages: Vec<&Page> = Vec::new();
    for one in notes {
        let page = &one.picked.page;
        if !pages.iter().any(|p| p.sanitized_url == page.sanitized_url) {
            pages.push(page);
        }
    }
    let Some(first) = pages.first() else {
        return String::new();
    };
    let viewport = |page: &Page| {
        format!(
            "**Viewport:** {}x{}",
            page.viewport_width, page.viewport_height
        )
    };
    let mixed = pages.len() > 1;
    let mut out = if mixed {
        vec!["## Design Feedback across pages".to_owned(), String::new()]
    } else {
        let mut out = vec![
            format!("## Design Feedback: {}", heading(&first.sanitized_url)),
            String::new(),
            format!("**URL:** {}", first.sanitized_url),
        ];
        if with_details {
            out.push(format!("**Browser tab id:** {tab}"));
            out.push(viewport(first));
        }
        out.push(String::new());
        out
    };
    for page in pages {
        let url = &page.sanitized_url;
        if mixed {
            out.push(format!("## Design Feedback: {}", inline(&heading(url))));
            out.push(String::new());
            out.push(format!("**URL:** {}", code(&inline(url))));
            if with_details {
                out.push(format!("**Browser tab id:** {}", code(tab)));
                out.push(viewport(page));
            }
            out.push(String::new());
        }
        for (at, one) in notes.iter().enumerate() {
            if one.picked.page.sanitized_url == *url {
                note(at, one, with_details, &mut out);
            }
        }
    }
    out.join("\n").trim_end().to_owned()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const BUTTON: &str = r#"{"page":{"sanitizedUrl":"http://localhost/a","title":"A"},
        "target":{"tagName":"button","selector":"button#go","textSnippet":"Go\u001b[201~",
        "accessibility":{"role":"button","accessibleName":"Go"},"rectViewport":{"x":1,"y":2,"width":30.4,"height":10},
        "computedStyles":{"display":"inline","color":"red","backgroundColor":"rgba(0, 0, 0, 0)"},
        "htmlSnippet":"<button id=\"go\">Go</button>"},"nearbyText":["Stop"],"ancestorPath":["div","body"]}"#;

    #[test]
    fn an_element_is_copied_as_orca_copies_it_and_without_control_characters() {
        let picked = Picked::read(BUTTON).expect("read");
        assert_eq!(
            picked.contents(),
            "Attached browser context from http://localhost/a\n\nSelected element:\nbutton\n\
             Accessible name: \"Go\"\nRole: button\nSelector: button#go\nDimensions: 30x10\n\n\
             Text content:\nGo[201~\n\nNearby context:\n- Stop\n\nComputed styles:\n  color: red\n\n\
             HTML:\n<button id=\"go\">Go</button>\n\nAncestor path: div > body"
        );
        assert_eq!(picked.label(), "button \"Go\"");
        assert_eq!(Picked::read("null"), None);
    }

    fn second_of(json: &str) -> Note {
        Note {
            picked: Picked::read(json).expect("read"),
            more: Vec::new(),
            comment: "Both".to_owned(),
            intent: Intent::Change,
            images: Vec::new(),
        }
    }

    #[test]
    fn annotations_are_said_as_orca_says_them() {
        let mut first = Note {
            picked: Picked::read(BUTTON).expect("read"),
            more: Vec::new(),
            comment: "Make it\nred".to_owned(),
            intent: Intent::Change,
            images: vec![PathBuf::from("/x/a.png")],
        };
        assert_eq!(
            feedback(std::slice::from_ref(&first), false, "t"),
            "## Design Feedback: /a\n\n**URL:** http://localhost/a\n\n### 1. button \"Go\"\n\
             **Intent:** change\n**Selector:** `button#go`\n**Text:** \"Go[201~\"\n\
             **Feedback:** Make it red\n**Images (open these files):**\n- `/x/a.png`"
        );
        let detailed = feedback(std::slice::from_ref(&first), true, "t");
        assert!(
            detailed.contains("**Bounds:** x=1, y=2, 30x10"),
            "{detailed}"
        );
        assert!(detailed.contains("```html\n<button"), "{detailed}");
        let mut second = first.clone();
        second.picked.page.sanitized_url = "http://localhost/b".to_owned();
        second.intent = Intent::Question;
        first.images.clear();
        let both = feedback(&[first, second], false, "t");
        assert!(
            both.starts_with("## Design Feedback across pages"),
            "{both}"
        );
        assert!(both.contains("## Design Feedback: /b\n\n**URL:** `http://localhost/b`"));
        assert!(both.contains("### 2. button \"Go\"\n**Intent:** question"));
        assert_eq!(feedback(&[], false, "t"), "");

        let mut other = Picked::read(BUTTON).expect("read");
        other.target.selector = "a.stop".to_owned();
        let together = Note {
            more: vec![other.clone()],
            ..second_of(BUTTON)
        };
        let said = feedback(std::slice::from_ref(&together), false, "t");
        assert!(
            said.contains("### 1. 2 selected elements\n**Intent:** change\n**Elements:**"),
            "{said}"
        );
        assert!(
            said.contains("- **[2]** button \"Go\" — Selector: `a.stop` | Text: \"Go[201~\""),
            "{said}"
        );
        let copied = contents_of(&[together.picked, other]);
        assert!(
            copied.starts_with("Attached browser context (2 elements) from http://localhost/a"),
            "{copied}"
        );
        assert!(copied.contains("[2] <button> \"Go\""), "{copied}");
    }
}
