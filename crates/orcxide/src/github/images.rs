//! An image of a comment or a description is uploaded to GitHub, as GitHub's own page does.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! src/main/github/attachments/image-attachment-upload.ts and src/shared/github/attachments/image-attachment.ts.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::fmt::Write as _;
use std::time::Duration;

use serde_json::Value;

use super::Gh;
use super::item::Target;
use crate::i18n::tr;

/// The largest image GitHub takes.
pub const MAX_BYTES: usize = 10 * 1024 * 1024;

/// The kind of a file by its name, of those GitHub takes.
pub fn kind_of(name: &str) -> Option<&'static str> {
    let (_, extension) = name.rsplit_once('.')?;
    match extension.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

/// The repository an image is uploaded for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl From<&Target> for Repository {
    fn from(target: &Target) -> Self {
        Self {
            host: target.host.to_ascii_lowercase(),
            owner: target.owner.clone(),
            name: target.name.clone(),
        }
    }
}

impl Repository {
    /// As `--repo` of `gh` takes it: `owner/name`, or with the host before it.
    pub fn named(named: &str) -> Option<Self> {
        let mut parts: Vec<&str> = named.split('/').collect();
        if parts.len() == 2 {
            parts.insert(0, "github.com");
        }
        let [host, owner, name] = parts[..] else {
            return None;
        };
        Some(Self {
            host: host.to_ascii_lowercase(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Only GitHub's own hosts take images.
    fn takes_images(&self) -> bool {
        self.host == "github.com"
            || self.host.strip_suffix(".ghe.com").is_some_and(|tenant| {
                !tenant.is_empty()
                    && !tenant.starts_with('-')
                    && !tenant.ends_with('-')
                    && tenant
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-')
            })
    }
}

/// `text` as a value in the query of an address.
fn encoded(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// Upload the image `bytes` of the kind `kind`; the address it has then.
///
/// # Errors
///
/// What to tell the user.
pub fn upload(
    gh: &Gh,
    repository: Option<&Repository>,
    name: &str,
    kind: Option<&str>,
    bytes: &[u8],
) -> Result<String, String> {
    let Some(kind) = kind else {
        return Err(tr(
            "GitHub images must be PNG, JPEG, GIF, WebP, or SVG. Use an image URL for another format.",
        )
        .to_owned());
    };
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(tr(
            "GitHub images must be nonempty and no larger than 10 MB. Choose a smaller image.",
        )
        .to_owned());
    }
    let unknown =
        || tr("GitHub could not find this repository. Reopen it and try again.").to_owned();
    let repository = repository.ok_or_else(unknown)?;
    if !repository.takes_images() {
        return Err(tr(
            "Image uploads are unavailable on this GitHub server. Attach the image in GitHub or use an image URL.",
        )
        .to_owned());
    }
    let Repository {
        host,
        owner,
        name: repo,
    } = repository;
    // Over two minutes it is given up, as in Orca.
    let gh = gh.within(Duration::from_secs(120));
    let failed = |said: String| {
        if gh.is_late() {
            return tr("The GitHub image upload timed out or was interrupted. Paste the image again to retry.")
                .to_owned();
        }
        if ["401", "403", "404"].iter().any(|code| said.contains(code)) {
            tr("GitHub could not upload this image with the selected account. Attach it in GitHub or use an image URL.")
        } else {
            tr("GitHub could not upload this image. Check your connection and paste it again to retry.")
        }
        .to_owned()
    };
    let asked = format!("repos/{owner}/{repo}");
    let found = gh
        .json(&["api", "--hostname", host, "--cache", "60s", &asked])
        .map_err(failed)?;
    let id = found["id"]
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or_else(unknown)?;
    let endpoint = format!(
        "https://uploads.{host}/user-attachments/assets?name={}&content_type={}&repository_id={id}",
        encoded(name),
        encoded(kind),
    );
    let length = format!("Content-Length: {}", bytes.len());
    let answer = gh
        .run_bytes(
            &[
                "api",
                "-X",
                "POST",
                &endpoint,
                "-H",
                "Content-Type: application/octet-stream",
                "-H",
                &length,
                "--input",
                "-",
            ],
            Some(bytes),
        )
        .map_err(failed)?;
    let answer: Value =
        serde_json::from_slice(&answer).map_err(|error| failed(error.to_string()))?;
    answer["url"]
        .as_str()
        .filter(|url| url.starts_with(&format!("https://{host}/user-attachments/")))
        .map(str::to_owned)
        .ok_or_else(|| {
            tr("GitHub did not return an image URL. Paste the image again to retry.").to_owned()
        })
}

#[cfg(test)]
mod tests {
    use super::{Repository, kind_of, upload};
    use crate::github::Gh;

    #[test]
    fn an_image_is_posted_to_the_uploads_of_the_host_of_its_repository() {
        let script = r#"case "$*" in
            *uploads.github.com/user-attachments/assets?name=a%20b.png\&content_type=image%2Fpng\&repository_id=7*)
                read -r bytes; echo "{\"url\":\"https://github.com/user-attachments/assets/$bytes\"}";;
            *repos/o/n) echo '{"id":7}';;
            *) echo "HTTP 404: $*" >&2; exit 1;;
        esac"#;
        let gh = Gh::new(
            &["sh", "-c", script, "gh"].map(str::to_owned),
            std::env::temp_dir(),
        );
        let repository = Repository::named("o/n");
        let posted = upload(
            &gh,
            repository.as_ref(),
            "a b.png",
            kind_of("a b.PNG"),
            b"bytes\n",
        );
        assert_eq!(
            posted.as_deref(),
            Ok("https://github.com/user-attachments/assets/bytes")
        );
        let refused = |repository: &str, kind| {
            upload(&gh, Repository::named(repository).as_ref(), "a", kind, b"x")
                .expect_err("refused")
        };
        assert!(refused("o/other", Some("image/png")).contains("selected account"));
        assert!(refused("git.example.com/o/n", Some("image/png")).contains("unavailable"));
        assert!(refused("o/n", None).contains("PNG, JPEG"));
    }
}
