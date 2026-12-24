//! What the context menu of a page needs of it, and the developer tools.

use std::fs;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::json;

use super::Session;

/// The script that says what is at a point of the page.
const UNDER: &str = include_str!("under.js");

/// What a context menu is about.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Under {
    /// A field that can be written into.
    pub editable: bool,
    /// The address a link leads to.
    pub link: String,
    /// The address a picture comes from.
    pub image: String,
    /// What is selected.
    pub selection: String,
    /// The address of the page.
    pub url: String,
}

impl Session {
    /// Press the right button at a point, and say what is there; nothing when the page shows a menu of its own.
    pub fn right_click(&mut self, x: f32, y: f32) -> Result<Option<Under>, String> {
        self.evaluate(
            "window.orcxideOwnMenu = false; \
             window.addEventListener('contextmenu', \
             event => { window.orcxideOwnMenu = event.defaultPrevented; }, { once: true })",
        )?;
        for (kind, buttons) in [("mousePressed", 2), ("mouseReleased", 0)] {
            self.call(
                "Input.dispatchMouseEvent",
                &json!({ "type": kind, "x": x, "y": y, "button": "right", "buttons": buttons,
                    "clickCount": 1 }),
            )?;
        }
        if self.evaluate("window.orcxideOwnMenu === true")? == true {
            return Ok(None);
        }
        let under = self.evaluate(&format!("({UNDER})({x}, {y})"))?;
        serde_json::from_value(under)
            .map(Some)
            .map_err(|error| error.to_string())
    }

    /// Do a command of editing, such as `selectAll`, where the keyboard is.
    pub fn edit(&mut self, command: &str) -> Result<(), String> {
        for kind in ["rawKeyDown", "keyUp"] {
            let mut event = json!({ "type": kind });
            if kind == "rawKeyDown" {
                event["commands"] = json!([command]);
            }
            self.call("Input.dispatchKeyEvent", &event)?;
        }
        Ok(())
    }

    /// The bytes of a picture that the page has loaded, or that its address holds.
    pub fn image(&mut self, url: &str) -> Result<Vec<u8>, String> {
        let decode = |data: &str| {
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|error| error.to_string())
        };
        if let Some((kind, data)) = url.strip_prefix("data:").and_then(|d| d.split_once(',')) {
            return if kind.ends_with(";base64") {
                decode(data)
            } else {
                Ok(percent_decoded(data))
            };
        }
        self.call("Page.enable", &json!({}))?;
        let tree = self.call("Page.getFrameTree", &json!({}))?;
        let frame = &tree["frameTree"]["frame"]["id"];
        let content = self.call(
            "Page.getResourceContent",
            &json!({ "frameId": frame, "url": url }),
        )?;
        let data = content["content"].as_str().unwrap_or_default();
        if content["base64Encoded"] == true {
            decode(data)
        } else {
            Ok(data.as_bytes().to_vec())
        }
    }

    /// Show the developer tools of the tab that is shown, in a tab of their own, which is then the one shown.
    pub fn inspect(&mut self) -> Result<(), String> {
        let tab = self.shown();
        let said = fs::read_to_string(self.profile.join("DevToolsActivePort"))
            .map_err(|error| error.to_string())?;
        let port = said.lines().next().unwrap_or_default();
        let inspected = format!("/devtools/page/{tab}");
        // The tools of a tab are opened once.
        let open = self.pages()?.into_iter().find(|page| {
            page.url.contains("/devtools/devtools_app.html") && page.url.ends_with(&inspected)
        });
        if let Some(open) = open {
            return self.show(&open.id);
        }
        self.open_page()?;
        self.navigate(&format!(
            "http://127.0.0.1:{port}/devtools/devtools_app.html?ws=127.0.0.1:{port}{inspected}"
        ))
    }
}

/// The bytes that a text with `%xx` in it stands for.
pub(super) fn percent_decoded(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        let escaped = after
            .get(..2)
            .filter(|_| first == b'%')
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        if let Some(byte) = escaped {
            bytes.push(byte);
            rest = &after[2..];
        } else {
            bytes.push(first);
            rest = after;
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::percent_decoded;

    #[test]
    fn a_picture_written_into_its_address_is_read_from_it() {
        assert_eq!(percent_decoded("%3Csvg%3E%zz%4"), b"<svg>%zz%4");
    }
}
