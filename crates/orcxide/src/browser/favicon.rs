// That a page's icon is shown on its tab follows Orca (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/renderer/src/components/tab-bar/browser-tabs/BrowserTab.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The icon that a page names. It is the browser that asks for it, so it goes where the page's own requests go: over
//! the host of a remote workspace, with the profile's cookies.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::Session;

/// The largest icon that is read.
const MAX_BYTES: usize = 256 * 1024;

/// The address of the icon of a page: the one it names, else that of its site.
const HREF: &str = "(() => { const named = document.querySelector('link[rel~=\"icon\"]'); \
if (named && named.href) return named.href; \
return location.protocol.startsWith('http') ? location.origin + '/favicon.ico' : ''; })()";

/// The bytes of a `data:` address that is written in base64.
fn carried(address: &str) -> Option<Vec<u8>> {
    let (kind, data) = address.strip_prefix("data:")?.split_once(',')?;
    kind.ends_with(";base64")
        .then(|| STANDARD.decode(data).ok())?
        .filter(|bytes| bytes.len() <= MAX_BYTES)
}

/// The icon of the page of the tab `tab`; none where the page has none, or does not answer.
pub fn fetch(profile: &Path, tab: &str) -> Option<Vec<u8>> {
    let mut session = Session::connect(profile).ok()?;
    session.listen(tab).ok()?;
    let asked = json!({ "expression": HREF, "returnByValue": true });
    let said = session.call("Runtime.evaluate", &asked).ok()?;
    let address = said["result"]["value"].as_str()?.to_owned();
    if address.starts_with("data:") {
        return carried(&address);
    }
    if !(address.starts_with("https://") || address.starts_with("http://")) {
        return None;
    }
    let loaded = session
        .call(
            "Network.loadNetworkResource",
            &json!({ "frameId": tab, "url": address,
                "options": { "disableCache": false, "includeCredentials": true } }),
        )
        .ok()?;
    let resource = &loaded["resource"];
    let handle = resource["stream"].clone();
    let found = (resource["success"] == true).then(|| read(&mut session, &handle));
    let _ = session.call("IO.close", &json!({ "handle": handle }));
    found?
}

/// The whole of the stream `handle`, while it is not too large.
fn read(session: &mut Session, handle: &Value) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    loop {
        let part = session.call("IO.read", &json!({ "handle": handle })).ok()?;
        let data = part["data"].as_str()?;
        if part["base64Encoded"] == true {
            bytes.extend(STANDARD.decode(data).ok()?);
        } else {
            bytes.extend(data.bytes());
        }
        if bytes.len() > MAX_BYTES {
            return None;
        }
        if part["eof"] == true {
            return Some(bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_that_a_page_carries_is_read_from_its_address() {
        assert_eq!(
            carried("data:image/png;base64,aGk=").as_deref(),
            Some(&b"hi"[..])
        );
        assert_eq!(carried("data:image/svg+xml,<svg/>"), None);
        assert_eq!(carried("https://example.com/favicon.ico"), None);
    }
}
