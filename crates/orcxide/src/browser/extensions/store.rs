//! Bringing an extension of the Chrome Web Store: its package is downloaded from Google over https, its signatures are
//! checked, and it is unpacked beside the profile. It is kept only once the person has said yes to what it asks for.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/extensions/web-store/browser-extension-webstore-download.ts` and
//! `installation/browser-extension-webstore-install.ts`. The shape of the address of a download is that of
//! electron-chrome-web-store (MIT, Samuel Maddock).
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde_json::Value;

use super::{Extension, Source, crx, is_id, keep, manifest, stored};
use crate::http::{self, Request};
use crate::i18n::{tr, trf};

const MOST_PACKAGE: u64 = 256 * 1024 * 1024;
const MOST_REDIRECTS: usize = 20;
const HOSTS: [&str; 4] = [
    "google.com",
    "googleusercontent.com",
    "googleapis.com",
    "gvt1.com",
];

/// Where the package of `id` is asked for by a browser of the major version `version`.
fn address(id: &str, version: u32) -> String {
    format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&acceptformat=crx3\
         &prodversion={version}.0.0.0&x=id%3D{id}%26installsource%3Dondemand%26uc"
    )
}

/// Whether a download may be asked of `address`.
fn allowed(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| {
        let host = url.host_str().unwrap_or_default();
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && HOSTS
                .iter()
                .any(|own| host == *own || host.ends_with(&format!(".{own}")))
    })
}

/// The package of `id`, followed only to addresses of Google.
fn download(curl: &[&str], id: &str, version: u32) -> Result<Vec<u8>, String> {
    let failed = || tr("The extension could not be downloaded").to_owned();
    let mut url = address(id, version);
    for _ in 0..=MOST_REDIRECTS {
        let request = Request {
            method: "GET",
            url: url.clone(),
            seconds: Some(120),
            ..Request::default()
        };
        let mut response = http::send(curl, &request).map_err(|_| failed())?;
        if matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            let next = response.header("location").unwrap_or_default();
            url = url::Url::parse(&url)
                .and_then(|base| base.join(next))
                .map_err(|_| failed())?
                .into();
            if !allowed(&url) {
                return Err(tr("Extension download was redirected away from Google").to_owned());
            }
            continue;
        }
        if response.status != 200 {
            let status = response.status.to_string();
            return Err(trf("Chrome Web Store download failed ({})", &[&status]));
        }
        let mut bytes = Vec::new();
        (&mut response.body)
            .take(MOST_PACKAGE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| failed())?;
        if u64::try_from(bytes.len()).map_or(true, |size| size > MOST_PACKAGE) {
            return Err(tr("Download is too large").to_owned());
        }
        // The store answers with nothing for what it will not give.
        if bytes.is_empty() {
            return Err(tr("Chrome Web Store returned no download for this extension").to_owned());
        }
        return Ok(bytes);
    }
    Err(failed())
}

/// An extension that is unpacked and waits for a yes.
#[derive(Debug, Clone)]
pub struct Staged {
    pub extension: Extension,
    folder: PathBuf,
}

/// Unpack the verified `archive` of `id` beside the profile, with its key in the manifest, so that the browser gives
/// it the id it has in the store.
fn stage_archive(profile: &Path, id: &str, key: &[u8], archive: &[u8]) -> Result<Staged, String> {
    let said = |error: std::io::Error| error.to_string();
    let folder = stored(profile, id).join(".staging");
    if folder.exists() {
        fs::remove_dir_all(&folder).map_err(said)?;
    }
    fs::create_dir_all(&folder).map_err(said)?;
    let staged = crx::unpack(archive, &folder)
        .map_err(|why| tr(why.said()).to_owned())
        .and_then(|()| {
            let file = folder.join("manifest.json");
            let text = fs::read_to_string(&file).map_err(said)?;
            let mut held: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
                .map_err(|_| tr("The folder has no readable manifest.json.").to_owned())?;
            held["key"] = base64::engine::general_purpose::STANDARD.encode(key).into();
            fs::write(&file, held.to_string()).map_err(said)?;
            let read = manifest(&folder).map_err(|why| tr(why).to_owned())?;
            let plain = |c: char| c.is_ascii_digit() || c == '.';
            if !read.version.chars().all(plain) || read.version.starts_with('.') {
                return Err(tr("Extension package has an invalid version").to_owned());
            }
            Ok(Extension {
                id: id.to_owned(),
                path: stored(profile, id).join(&read.version),
                name: read.name,
                version: read.version,
                source: Source::Webstore,
                enabled: true,
                reloaded: 0,
                permissions: read.permissions,
                hosts: read.hosts,
            })
        });
    match staged {
        Ok(extension) => Ok(Staged { extension, folder }),
        Err(error) => {
            // What could not be used is not left behind.
            let _ = fs::remove_dir_all(&folder);
            Err(error)
        }
    }
}

/// Download `id` for the profile in `profile`.
pub fn stage(curl: &[&str], profile: &Path, id: &str, version: u32) -> Result<Staged, String> {
    if !is_id(id) {
        return Err(tr("The extension could not be downloaded").to_owned());
    }
    let package = download(curl, id, version)?;
    let verified = crx::verify(&package, id).map_err(|why| tr(why.said()).to_owned())?;
    stage_archive(profile, id, verified.key, verified.archive)
}

impl Staged {
    /// Keep it, turned on, in the profile it was downloaded for.
    pub fn commit(self, profile: &Path) -> Result<Extension, String> {
        let said = |error: std::io::Error| error.to_string();
        if self.extension.path.exists() {
            fs::remove_dir_all(&self.extension.path).map_err(said)?;
        }
        fs::rename(&self.folder, &self.extension.path).map_err(said)?;
        keep(profile, self.extension.clone())?;
        Ok(self.extension)
    }

    pub fn discard(self) {
        // Nothing lists it; the next download of it starts over.
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::browser::extensions::list;
    use crate::browser::import::sources::tests::scratch;

    /// What a download of the extension `id` would leave, without the store.
    pub fn staged(profile: &Path, id: &str, name: &str) -> Staged {
        let manifest = format!(
            r#"{{"manifest_version": 3, "name": "{name}", "version": "1.0", "permissions": ["tabs"]}}"#
        );
        let archive = crx::tests::zip(&[("manifest.json", &manifest)]);
        stage_archive(profile, id, b"made-up key", &archive).expect("staged")
    }

    #[test]
    fn only_addresses_of_google_are_followed() {
        assert!(allowed(&address("a", 140)));
        assert!(allowed(
            "https://clients2.googleusercontent.com/crx/blobs/x"
        ));
        for wrong in [
            "http://clients2.google.com/x",
            "https://google.com.evil.test/x",
            "https://notgoogle.com/x",
            "https://user@google.com/x",
            "https://google.com:8443/x",
        ] {
            assert!(!allowed(wrong), "{wrong}");
        }
    }

    /// A `curl` that answers with `head`, whatever it is asked.
    fn curl(directory: &Path, head: &str) -> String {
        let file = directory.join("curl");
        fs::write(
            &file,
            format!("cat >/dev/null\nprintf '{head}\\r\\n\\r\\n'\n"),
        )
        .expect("script");
        file.display().to_string()
    }

    #[test]
    fn a_download_is_not_followed_away_from_google() {
        let root = scratch("store-redirect");
        let away = curl(
            &root,
            "HTTP/1.1 302 Found\\r\\nLocation: https://evil.test/x",
        );
        let refused = download(&["sh", &away], &"a".repeat(32), 140);
        assert_eq!(
            refused.err().as_deref(),
            Some("Extension download was redirected away from Google")
        );
        let gone = curl(&root, "HTTP/1.1 404 Not Found");
        let refused = download(&["sh", &gone], &"a".repeat(32), 140);
        assert_eq!(
            refused.err().as_deref(),
            Some("Chrome Web Store download failed (404)")
        );
    }

    #[test]
    fn a_staged_extension_is_listed_only_once_it_is_kept() {
        let profile = scratch("store-staged");
        let id = "a".repeat(32);
        let first = staged(&profile, &id, "Made");
        assert_eq!(list(&profile), []);
        first.discard();
        let kept = staged(&profile, &id, "Made")
            .commit(&profile)
            .expect("kept");
        assert_eq!(list(&profile), std::slice::from_ref(&kept));
        let read = fs::read_to_string(kept.path.join("manifest.json")).expect("manifest");
        assert!(read.contains("bWFkZS11cCBrZXk="));
    }
}
