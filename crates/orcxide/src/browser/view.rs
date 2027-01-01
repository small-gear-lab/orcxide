//! How the view of the window last showed the pages, for `orcxide browser` to show them the same: the agents of Orca
//! act on the very page that is seen, with its size, zoom, "Viewport Size", "Appearance" and "Fit to Width". Ours speak
//! to the browser in a connection of their own, and what a page is told holds only for as long as that does.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::display::{self, Scheme};
use super::{Session, viewport, zoom};

/// The file of the profile that holds it.
const KEPT: &str = "orcxide-view.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    /// The room of the page in the window.
    pub size: (u32, u32),
    /// The appearance of the window.
    pub scheme: Scheme,
    /// The zoom in percent of the sites that have none of their own.
    pub zoom: u16,
    /// The "Viewport Size" of the tabs that have one.
    pub viewports: BTreeMap<String, String>,
}

pub fn keep(profile: &Path, view: &View) -> Result<(), String> {
    let written = serde_json::to_vec(view).map_err(|error| error.to_string())?;
    fs::write(profile.join(KEPT), written).map_err(|error| error.to_string())
}

/// What the window last showed the pages in; none where no window has shown one.
pub fn kept(profile: &Path) -> Option<View> {
    let read = fs::read(profile.join(KEPT)).ok()?;
    serde_json::from_slice(&read).ok()
}

/// Show the page as the window last did; as the browser has it where no window has shown one.
pub fn apply(session: &mut Session, profile: &Path) -> Result<(), String> {
    let tab = session.shown();
    apply_to(session, profile, &tab).map(drop)
}

/// [`apply`] to the tab `tab`, which the session speaks to. Gives the size its picture has in the window.
pub fn apply_to(
    session: &mut Session,
    profile: &Path,
    tab: &str,
) -> Result<Option<(u32, u32)>, String> {
    let Some(view) = kept(profile) else {
        return Ok(None);
    };
    let url = session.place()?.url;
    // What `orcxide browser viewport` and `set media` hold stays as they said.
    let held = super::hold::held_of(profile, tab);
    if let Some(viewport) = &held.viewport {
        return Ok(Some((viewport.width, viewport.height)));
    }
    let screen = view.viewports.get(tab);
    let screen = screen.and_then(|id| viewport::preset(id));
    let percent = zoom::of(profile, &url, view.zoom);
    session.resize(view.size.0, view.size.1, percent, screen)?;
    let site = display::site(&url);
    let shown = site.as_deref().map(|site| display::of(profile, site));
    let scheme = shown.and_then(|shown| shown.color_scheme);
    if held.media.is_none() {
        session.color_scheme(scheme.unwrap_or(view.scheme))?;
    }
    if let Some(site) = site
        && shown.is_some_and(|shown| shown.fit_width)
    {
        session.fit_width(true, &site)?;
    }
    Ok(Some(
        screen.map_or(view.size, |screen| (screen.width, screen.height)),
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::browser::tests::stand_in;

    #[test]
    fn a_command_is_shown_the_page_as_the_window_showed_it() {
        let history = json!({ "currentIndex": 0, "entries": [{ "url": "https://example.com/" }] });
        let none = json!({});
        // The address, the size, the focus and the appearance.
        let (profile, browser) = stand_in("view", vec![history, none.clone(), none.clone(), none]);
        let mut session = Session::connect(&profile).expect("connect");
        // With nothing kept, the page is left as it is: nothing is asked.
        apply(&mut session, &profile).expect("none");
        let view = View {
            size: (640, 480),
            scheme: Scheme::Dark,
            zoom: 100,
            viewports: BTreeMap::new(),
        };
        keep(&profile, &view).expect("kept");
        let light = display::Display {
            color_scheme: Some(Scheme::Light),
            fit_width: false,
        };
        display::keep(&profile, "example.com", light).expect("kept");
        apply(&mut session, &profile).expect("applied");

        let asked = browser.join().expect("asked");
        assert_eq!(asked[1]["params"]["width"], 640.0);
        assert_eq!(asked[3]["params"]["features"][0]["value"], "light");
        fs::remove_dir_all(&profile).expect("remove");
    }
}
