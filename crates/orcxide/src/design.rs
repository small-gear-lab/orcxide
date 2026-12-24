//! Design mode: an element picked from a page, as it is told to an agent.
//!
//! The fields, their limits and the texts are ported from Orca (<https://github.com/stablyai/orca>) at commit
//! f1b33602821c: `src/shared/browser/element-grab/browser-grab-types.ts` and
//! `src/shared/browser/annotations/browser-element-clipboard.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::Deserialize;

use crate::github::item::clean;

/// The script of the page that describes the element at a point, as a function of `x` and `y`.
pub const GRAB: &str = include_str!("design/grab.js");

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

    /// The style named `name`, when it says something.
    fn style(&self, name: &str, absent: &str) -> Option<&str> {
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
}
