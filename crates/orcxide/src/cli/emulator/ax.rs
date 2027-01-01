//! The accessibility tree that `uiautomator dump` writes, and finding an element by what it is labelled.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35e:
//! `src/main/emulator/android/uiautomator-tree.ts` and `src/cli/emulator/emulator-ax-match.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_desc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clickable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focused: Option<bool>,
    /// Where it is, as parts of the screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<Frame>,
    pub children: Vec<Self>,
}

fn decoded(value: &str) -> String {
    let mut rest = value;
    let mut out = String::new();
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let named = rest.find(';').and_then(|end| {
            let body = &rest[1..end];
            let found = match body {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => body.strip_prefix('#').and_then(|number| {
                    let code = number.strip_prefix('x').map_or_else(
                        || number.parse().ok(),
                        |hex| u32::from_str_radix(hex, 16).ok(),
                    );
                    code.and_then(char::from_u32)
                }),
            };
            found.map(|found| (found, end))
        });
        let (next, used) = named.unwrap_or(('&', 0));
        out.push(next);
        rest = &rest[used + 1..];
    }
    out.push_str(rest);
    out
}

/// A tag as it is written: its name, its attributes, and whether it ends itself.
struct Tag<'a> {
    name: &'a str,
    attributes: Vec<(&'a str, String)>,
    closed: bool,
}

fn tag(text: &str) -> Result<Tag<'_>, String> {
    let closed = text.ends_with('/');
    let text = text.strip_suffix('/').unwrap_or(text);
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let (name, mut rest) = text.split_at(end);
    let mut attributes = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return Ok(Tag {
                name,
                attributes,
                closed,
            });
        }
        let (key, value) = rest.split_once('=').ok_or("an attribute without a value")?;
        let value = value.trim_start();
        let quote = value
            .chars()
            .next()
            .filter(|c| *c == '"' || *c == '\'')
            .ok_or("an attribute value without quotes")?;
        let end = value[1..]
            .find(quote)
            .ok_or("an attribute without an end")?;
        attributes.push((key.trim(), decoded(&value[1..=end])));
        rest = &value[end + 2..];
    }
}

/// Where the tag that starts `text` ends, which a `>` in quotes does not do.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    text.char_indices().find_map(|(at, c)| {
        match quote {
            Some(open) if c == open => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(at),
            Some(_) | None => {}
        }
        None
    })
}

fn node(attributes: &[(&str, String)], screen: Option<(f64, f64)>) -> Node {
    let said = |name: &str| {
        let found = attributes.iter().find(|(key, _)| *key == name)?;
        Some(found.1.as_str()).filter(|value| !value.is_empty())
    };
    let text = |name: &str| said(name).map(str::to_owned);
    let flag = |name: &str| said(name).and_then(|value| value.parse().ok());
    Node {
        class_name: text("class"),
        text: text("text"),
        resource_id: text("resource-id"),
        content_desc: text("content-desc"),
        package_name: text("package"),
        clickable: flag("clickable"),
        enabled: flag("enabled"),
        focused: flag("focused"),
        frame: said("bounds").zip(screen).and_then(|(bounds, screen)| {
            // `[left,top][right,bottom]`
            let numbers: Vec<f64> = bounds
                .split(['[', ']', ','])
                .filter(|part| !part.is_empty())
                .map(str::parse)
                .collect::<Result<_, _>>()
                .ok()?;
            let [left, top, right, bottom] = numbers[..] else {
                return None;
            };
            let round = |part: f64| (part * 10_000.0).round() / 10_000.0;
            Some(Frame {
                x: round(left / screen.0),
                y: round(top / screen.1),
                width: round((right - left) / screen.0),
                height: round((bottom - top) / screen.1),
            })
        }),
        children: Vec::new(),
    }
}

/// The nodes of a dump. `natural` is the size of the screen as it stands; the dump says how it is turned.
pub fn parse(xml: &str, natural: Option<(u32, u32)>) -> Result<Vec<Node>, String> {
    let broken = |why: &str| format!("Failed to parse uiautomator XML: {why}");
    let mut rest = xml;
    let mut screen = None;
    // The elements that are open: a `node`, or nothing for another element.
    let mut open: Vec<Option<Node>> = Vec::new();
    let mut top = Vec::new();
    let mut seen = false;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        let end = tag_end(rest).ok_or_else(|| broken("an unterminated tag"))?;
        let inside = &rest[..end];
        rest = &rest[end + 1..];
        if inside.starts_with(['?', '!']) {
            continue;
        }
        let closing = inside.starts_with('/');
        let Tag {
            name,
            attributes,
            closed,
        } = if closing {
            Tag {
                name: "",
                attributes: Vec::new(),
                closed: true,
            }
        } else {
            tag(inside).map_err(|why| broken(&why))?
        };
        if name == "hierarchy" {
            seen = true;
            let turned = attributes
                .iter()
                .any(|(key, value)| *key == "rotation" && (value == "1" || value == "3"));
            screen = natural.map(|(width, height)| {
                let (width, height) = (f64::from(width), f64::from(height));
                if turned {
                    (height, width)
                } else {
                    (width, height)
                }
            });
        }
        if !closing {
            open.push((name == "node").then(|| node(&attributes, screen)));
        }
        if closing || closed {
            let done = open.pop().ok_or_else(|| broken("a tag closes nothing"))?;
            if let Some(done) = done {
                match open.iter_mut().rev().find_map(Option::as_mut) {
                    Some(parent) => parent.children.push(done),
                    None => top.push(done),
                }
            }
        }
    }
    if !seen || !open.is_empty() {
        return Err(broken("it is not whole"));
    }
    Ok(top)
}

/// The middle of each element on screen that `test` takes the label of; the innermost ones only.
fn matches(node: &Node, test: &dyn Fn(&str) -> bool, found: &mut Vec<(f64, f64, bool)>) {
    let before = found.len();
    for child in &node.children {
        matches(child, test, found);
    }
    if found.len() > before {
        return;
    }
    let labelled = [&node.text, &node.content_desc]
        .into_iter()
        .flatten()
        .any(|label| test(label.trim()));
    if let Some(frame) = node.frame.filter(|f| f.width > 0.0 && f.height > 0.0)
        && labelled
    {
        let (x, y) = (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0);
        if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) {
            found.push((x, y, node.enabled != Some(false)));
        }
    }
}

/// Where the elements labelled `label` are: those with it as the whole label, else as one of its lines.
pub fn find(tree: &[Node], label: &str) -> Vec<(f64, f64, bool)> {
    let wanted = label.trim();
    let all = |test: &dyn Fn(&str) -> bool| {
        let mut found = Vec::new();
        for node in tree {
            matches(node, test, &mut found);
        }
        found
    };
    let whole = all(&|label| label == wanted);
    if whole.is_empty() {
        all(&|label| label.split('\n').any(|line| line.trim() == wanted))
    } else {
        whole
    }
}

/// Whether the tree says where anything is.
pub fn has_frames(tree: &[Node]) -> bool {
    tree.iter().any(|node| {
        node.frame.is_some_and(|f| f.width > 0.0 && f.height > 0.0) || has_frames(&node.children)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation="1">
<node class="a.Frame" text="" bounds="[0,0][200,100]">
<node text="OK &amp; go > now" enabled="true" bounds="[0,0][100,50]" />
<node content-desc="Close&#10;Button" enabled="false" bounds="[100,50][200,100]"/>
</node></hierarchy>UI hierchary dumped to: /dev/tty"#;

    #[test]
    fn an_element_is_found_by_its_label_where_the_turned_screen_has_it() {
        let tree = parse(DUMP, Some((100, 200))).expect("parsed");
        assert_eq!(tree[0].children.len(), 2);
        assert_eq!(find(&tree, "OK & go > now"), [(0.25, 0.25, true)]);
        // One line of a label will do.
        assert_eq!(find(&tree, "Close"), [(0.75, 0.75, false)]);
        assert_eq!(find(&tree, "Absent"), []);
        assert!(has_frames(&tree));
        assert!(!has_frames(&parse(DUMP, None).expect("parsed")));
        assert!(parse("<hierarchy><node>", None).is_err());
        assert!(parse("", None).is_err());
    }
}
