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
        let inspected = format!("/devtools/page/{tab}");
        let pages = self.pages()?;
        // The frontend of the browser takes one view of a page at a time well.
        self.close_tools(&tab)?;
        // The tools of a tab are opened once.
        let open = pages.into_iter().find(|page| {
            page.url.contains("/devtools/devtools_app.html") && page.url.ends_with(&inspected)
        });
        if let Some(open) = open {
            return self.show(&open.id);
        }
        let address = self.tools_address("", &tab)?;
        self.open_page()?;
        self.navigate(&address)
    }

    fn tools_address(&self, mark: &str, tab: &str) -> Result<String, String> {
        let said = fs::read_to_string(self.profile.join("DevToolsActivePort"))
            .map_err(|error| error.to_string())?;
        let port = said.lines().next().unwrap_or_default();
        Ok(format!(
            "http://127.0.0.1:{port}/devtools/devtools_app.html?{mark}ws=127.0.0.1:{port}/devtools/page/{tab}"
        ))
    }

    /// The developer tools that are docked to a tab, as `(tab, tools)`. The tools are a page of the browser that no
    /// list of tabs has.
    pub fn docked_tools(&mut self) -> Result<Vec<(String, String)>, String> {
        self.pages()?;
        Ok(self.docked.clone())
    }

    /// The developer tools to dock to the tab that is shown: those it has, or new ones. A browser with a window of its
    /// own has them in a tab instead, and gives none: a page that draws nowhere in its window would not draw here.
    pub fn dock_tools(&mut self) -> Result<Option<(String, String)>, String> {
        if super::has_window() {
            return self.inspect().map(|()| None);
        }
        let tab = self.shown();
        let kept = self.docked_tools()?;
        if let Some(found) = kept.into_iter().find(|(of, _)| *of == tab) {
            return Ok(Some(found));
        }
        let url = self.tools_address(DOCK_MARK, &tab)?;
        // A window of its own, behind: the page that is inspected keeps drawing.
        let new = json!({ "url": url, "newWindow": true, "background": true });
        let created = self.of_browser("Target.createTarget", &new)?;
        let tools = created["targetId"].as_str().unwrap_or_default();
        Ok(Some((tab, tools.to_owned())))
    }

    /// Close the developer tools that are docked to `tab`, if there were any when the tabs were listed last.
    pub fn close_tools(&mut self, tab: &str) -> Result<(), String> {
        let docked = self.docked.iter().filter(|(of, _)| of == tab);
        let docked: Vec<String> = docked.map(|(_, tools)| tools.clone()).collect();
        for tools in docked {
            self.of_browser("Target.closeTarget", &json!({ "targetId": tools }))?;
        }
        Ok(())
    }
}

/// What marks the address of developer tools that are docked.
pub(super) const DOCK_MARK: &str = "orcxide=dock&";

/// The `(tab, tools)` of a target that is the docked developer tools of a tab.
pub(super) fn docked(target: &serde_json::Value) -> Option<(String, String)> {
    let url = target["url"].as_str()?;
    let (_, asked) = url.split_once("/devtools/devtools_app.html?")?;
    let (_, tab) = asked
        .strip_prefix(DOCK_MARK)?
        .rsplit_once("/devtools/page/")?;
    Some((tab.to_owned(), target["targetId"].as_str()?.to_owned()))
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
    use super::{docked, percent_decoded};

    #[test]
    fn closing_a_tab_closes_the_tools_docked_to_it() {
        use serde_json::json;

        let url = "http://127.0.0.1:1/devtools/devtools_app.html?orcxide=dock&ws=127.0.0.1:1/devtools/page/A";
        let targets = json!({ "targetInfos": [
            { "targetId": "A", "type": "page", "url": "https://example.com/" },
            { "targetId": "T", "type": "page", "url": url },
        ] });
        let (profile, browser) = crate::browser::tests::stand_in("tools", vec![targets, json!({})]);
        let mut session = crate::browser::Session::connect(&profile).expect("connected");
        assert_eq!(session.pages().expect("tabs").len(), 1);
        session.close_tools("A").expect("closed");
        let asked = browser.join().expect("asked");
        assert_eq!(asked[1]["method"], "Target.closeTarget");
        assert_eq!(asked[1]["params"]["targetId"], "T");
    }

    #[test]
    fn only_docked_developer_tools_are_hidden_from_the_tabs() {
        let target = |url: &str| serde_json::json!({ "targetId": "T", "url": url });
        let tools = "http://127.0.0.1:1/devtools/devtools_app.html";
        let page = "ws=127.0.0.1:1/devtools/page/A";
        assert_eq!(
            docked(&target(&format!("{tools}?orcxide=dock&{page}"))),
            Some(("A".to_owned(), "T".to_owned()))
        );
        assert_eq!(docked(&target(&format!("{tools}?{page}"))), None);
        assert_eq!(docked(&target("https://example.com/?orcxide=dock&")), None);
    }

    #[test]
    fn a_picture_written_into_its_address_is_read_from_it() {
        assert_eq!(percent_decoded("%3Csvg%3E%zz%4"), b"<svg>%zz%4");
    }
}
