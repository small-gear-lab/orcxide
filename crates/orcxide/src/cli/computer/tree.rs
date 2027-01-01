//! The accessibility tree of a window as text, with a number for every element, and what is sought in it.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6:
//! `native/computer-use-linux/runtime.py` and `src/cli/computer/computer-tree-query.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

/// As many elements are listed, and as deep.
pub const MOST: usize = 1200;
pub const DEEPEST: usize = 64;

/// What a node of an application says of itself.
#[derive(Debug, Default, Clone)]
pub struct Said {
    pub role: String,
    pub name: String,
    /// The identifier its program gave it.
    pub id: String,
    /// The text or the number it holds.
    pub value: String,
    pub actions: Vec<String>,
    pub disabled: bool,
    pub focused: bool,
}

/// Where the nodes are read from.
pub trait Source {
    type Node: Clone;
    fn said(&self, node: &Self::Node) -> Said;
    fn children(&self, node: &Self::Node) -> Vec<Self::Node>;
}

/// One element that was listed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Element {
    pub index: usize,
    pub depth: usize,
    /// The places among the children on the way from the window.
    pub path: Vec<usize>,
    pub role: String,
    pub name: String,
    pub disabled: bool,
    pub focused: bool,
    /// The line of it, without the indentation.
    pub line: String,
}

#[derive(Debug, Default)]
pub struct Listing {
    pub elements: Vec<Element>,
    /// What stands after the element of each of these numbers: how many more were not shown.
    pub more: Vec<(usize, usize, usize)>,
    pub truncated: bool,
}

const GENERIC: [&str; 4] = ["panel", "filler", "unknown", "section"];
const TEXTS: [&str; 4] = ["label", "static", "static text", "text"];
/// What these are labelled with says all of them.
const COMPACT: [&str; 10] = [
    "button",
    "check box",
    "checkbox",
    "combo box",
    "heading",
    "link",
    "menu item",
    "page tab",
    "push button",
    "radio button",
];
/// Actions that every element of a kind has, and that a click does.
const NOISY: [&str; 7] = [
    "click",
    "press",
    "show default ui",
    "show alternate ui",
    "show menu",
    "scroll to visible",
    "raise",
];

/// On one line.
fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether what `said` holds is not to be told.
fn secret(said: &Said) -> bool {
    let label = format!("{} {} {}", said.role, said.name, said.id).to_lowercase();
    [
        "password",
        "passcode",
        "secret",
        "one-time code",
        "verification code",
    ]
    .iter()
    .any(|term| label.contains(term))
        || label
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == "pin")
}

fn meaningful(actions: &[String]) -> Vec<String> {
    actions
        .iter()
        .filter(|action| !NOISY.contains(&action.trim().to_lowercase().as_str()))
        .map(|action| clean(&action.replace('_', " ")))
        .collect()
}

struct Walk<'a, S: Source> {
    source: &'a S,
    listing: Listing,
}

impl<S: Source> Walk<'_, S> {
    fn read(&self, node: &S::Node) -> Said {
        let mut said = self.source.said(node);
        if secret(&said) {
            "[redacted]".clone_into(&mut said.value);
        }
        said
    }

    /// The texts under a node that has none of its own.
    fn texts(&self, node: &S::Node, depth: usize, found: &mut Vec<String>) {
        if found.len() >= 6 || depth > 3 {
            return;
        }
        let said = self.read(node);
        if TEXTS.contains(&said.role.as_str()) || said.role == "link" {
            for raw in [&said.name, &said.value] {
                let text: String = clean(raw).chars().take(80).collect();
                if !text.is_empty() && !found.contains(&text) && found.len() < 6 {
                    found.push(text);
                }
            }
        }
        for child in self.source.children(node) {
            self.texts(&child, depth + 1, found);
        }
    }

    fn all(&mut self, nodes: &[S::Node], depth: usize, path: &[usize]) {
        for (at, node) in nodes.iter().enumerate() {
            if self.listing.elements.len() >= MOST || depth > DEEPEST {
                self.listing.truncated = true;
                let after = self.listing.elements.len();
                self.listing.more.push((after, depth, nodes.len() - at));
                return;
            }
            let mut path = path.to_vec();
            path.push(at);
            self.node(node, depth, &path);
        }
    }

    fn node(&mut self, node: &S::Node, depth: usize, path: &[usize]) {
        let said = self.read(node);
        let role = said.role.to_lowercase();
        let title = if said.name.is_empty() {
            &said.id
        } else {
            &said.name
        };
        let value = clean(&said.value);
        let whole = COMPACT.contains(&role.as_str()) && (!title.is_empty() || !value.is_empty());
        let children = if whole {
            Vec::new()
        } else {
            self.source.children(node)
        };
        let actions = meaningful(&said.actions);
        // A box around a single thing says nothing of its own.
        if GENERIC.contains(&role.as_str())
            && title.is_empty()
            && value.is_empty()
            && actions.is_empty()
            && children.len() <= 1
        {
            self.all(&children, depth, path);
            return;
        }
        let index = self.listing.elements.len();
        let mut line = format!("{index} {}", said.role);
        if said.disabled {
            line.push_str(" (disabled)");
        }
        let title = clean(title);
        if !title.is_empty() {
            let _ = write!(line, " {title}");
        }
        if !value.is_empty() && value != title {
            let text = TEXTS.contains(&role.as_str()) || role == "entry" || role == "text entry";
            let lead = if text { " " } else { ", Value: " };
            let _ = write!(line, "{lead}{value}");
        }
        if ["row", "table row", "list item"].contains(&role.as_str()) {
            let mut texts = Vec::new();
            self.texts(node, 0, &mut texts);
            let texts = texts.join(" ");
            if !texts.is_empty() && texts != title {
                let _ = write!(line, ", Text: {texts}");
            }
        }
        if !actions.is_empty() {
            let _ = write!(line, ", Secondary Actions: {}", actions.join(", "));
        }
        self.listing.elements.push(Element {
            index,
            depth,
            path: path.to_vec(),
            role: said.role,
            name: said.name,
            disabled: said.disabled,
            focused: said.focused,
            line,
        });
        self.all(&children, depth + 1, path);
    }
}

/// List what is under `root`, which is at `path` from the window.
pub fn list<S: Source>(source: &S, root: &S::Node, path: &[usize]) -> Listing {
    let mut walk = Walk {
        source,
        listing: Listing::default(),
    };
    walk.node(root, 0, path);
    walk.listing
}

/// The elements whose line, without its number, holds `query`, whatever its case.
pub fn matching<'a>(elements: &'a [Element], query: &str) -> Vec<&'a Element> {
    let query = query.to_lowercase();
    elements
        .iter()
        .filter(|element| {
            let text = element.line.split_once(' ').map_or("", |(_, text)| text);
            text.to_lowercase().contains(&query)
        })
        .collect()
}

/// Whether some element holds `text` with neither it nor one around it disabled.
pub fn enabled(elements: &[Element], text: &str) -> bool {
    let mut off: Option<usize> = None;
    let wanted: Vec<usize> = matching(elements, text).iter().map(|e| e.index).collect();
    elements.iter().any(|element| {
        if off.is_some_and(|depth| element.depth <= depth) {
            off = None;
        }
        if off.is_none() && element.disabled {
            off = Some(element.depth);
        }
        off.is_none() && wanted.contains(&element.index)
    })
}

impl Listing {
    /// The tree as text. With `query` or `most`, only those and what is around them.
    pub fn text(&self, query: Option<&str>, most: Option<usize>) -> String {
        let candidates = query.map_or_else(
            || self.elements.iter().collect(),
            |query| matching(&self.elements, query),
        );
        let shown: Vec<usize> = candidates
            .iter()
            .take(most.unwrap_or(usize::MAX))
            .map(|element| element.index)
            .collect();
        let mut keep = vec![false; self.elements.len()];
        let mut around: Vec<usize> = Vec::new();
        for element in &self.elements {
            around.truncate(element.depth);
            if shown.contains(&element.index) {
                for &ancestor in &around {
                    keep[ancestor] = true;
                }
                keep[element.index] = true;
            }
            around.push(element.index);
        }
        let mut text = String::new();
        if let Some(query) = query {
            if candidates.is_empty() {
                let _ = writeln!(text, "No elements match \"{query}\".");
            } else {
                let which = if shown.len() == candidates.len() {
                    "them".to_owned()
                } else {
                    format!("the first {}", shown.len())
                };
                let _ = writeln!(
                    text,
                    "{} of {} elements match \"{query}\"; showing {which} with their ancestors.",
                    candidates.len(),
                    self.elements.len()
                );
            }
        } else if shown.len() < self.elements.len() {
            let _ = writeln!(
                text,
                "Showing the first {} of {} elements.",
                shown.len(),
                self.elements.len()
            );
        }
        let narrowed = query.is_some() || most.is_some();
        for element in &self.elements {
            if keep[element.index] {
                let indent = "\t".repeat(element.depth);
                let _ = writeln!(text, "{indent}{}", element.line);
            }
            for &(_, depth, more) in self
                .more
                .iter()
                .filter(|(after, ..)| !narrowed && *after == element.index + 1)
            {
                let indent = "\t".repeat(depth);
                let _ = writeln!(text, "{indent}... {more} more not shown (snapshot limit)");
            }
        }
        text.trim_end().to_owned()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[derive(Clone)]
    pub struct Node(pub Said, pub Vec<Self>);

    pub struct Fake;

    impl Source for Fake {
        type Node = Node;
        fn said(&self, node: &Node) -> Said {
            node.0.clone()
        }
        fn children(&self, node: &Node) -> Vec<Node> {
            node.1.clone()
        }
    }

    pub fn node(role: &str, name: &str, children: Vec<Node>) -> Node {
        let said = Said {
            role: role.to_owned(),
            name: name.to_owned(),
            ..Said::default()
        };
        Node(said, children)
    }

    fn window() -> Node {
        let mut password = node("password text", "Password", vec![]);
        "hunter2".clone_into(&mut password.0.value);
        let mut off = node("panel", "Billing", vec![node("push button", "Pay", vec![])]);
        off.0.disabled = true;
        let mut save = node("push button", "Save", vec![node("label", "Save", vec![])]);
        save.0.actions = vec![
            "click".to_owned(),
            "show menu".to_owned(),
            "save_as".to_owned(),
        ];
        node(
            "frame",
            "Editor",
            vec![node("filler", "", vec![save]), password, off],
        )
    }

    #[test]
    fn a_window_is_listed_with_numbers_and_without_secrets() {
        let listing = list(&Fake, &window(), &[0]);
        assert_eq!(
            listing.text(None, None),
            "0 frame Editor\n\t1 push button Save, Secondary Actions: save as\n\t2 password text Password, Value: \
             [redacted]\n\t3 panel (disabled) Billing\n\t\t4 push button Pay"
        );
        // The box around the button is left out, and the way to it still goes through it.
        assert_eq!(listing.elements[1].path, [0, 0, 0]);
    }

    #[test]
    fn a_search_shows_what_is_around_and_knows_what_is_disabled() {
        let listing = list(&Fake, &window(), &[0]);
        assert_eq!(
            listing.text(Some("pay"), None),
            "1 of 5 elements match \"pay\"; showing them with their ancestors.\n0 frame Editor\n\t3 panel (disabled) \
             Billing\n\t\t4 push button Pay"
        );
        assert!(enabled(&listing.elements, "save"));
        assert!(!enabled(&listing.elements, "pay"));
    }
}
