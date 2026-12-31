//! Pictures of the web in what others wrote, and the avatars beside their names. They are asked for with `curl`; a
//! token goes only to the address that it belongs to.
//!
//! The initials of an avatar, and where an avatar of GitHub is, follow Orca (<https://github.com/stablyai/orca>,
//! commit f1b33602821c): src/renderer/src/components/github/github-user-avatar.tsx. Where a picture is shown and
//! where only its link is follows src/renderer/src/components/comment-markdown/.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::Write as _;
use std::process::{Command, Stdio};
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::text::TextView;
use gpui_kit::*;

use super::file_view::preview::held;
use crate::github::forges::Env;
use crate::github::trackers::{self, Tracker};

/// The largest picture that is read.
const MAX_BYTES: usize = 10 * 1024 * 1024;

/// The addresses whose pictures need a token, each with its `Authorization`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Signed(Vec<(String, String)>);

impl Signed {
    /// What the trackers that are set up need: Linear for what was uploaded to it, Jira for its attachments.
    pub(super) fn of(env: Env) -> Self {
        let mut signed = Vec::new();
        if let Ok(linear) = trackers::configured(Tracker::Linear, env) {
            signed.push((
                "https://uploads.linear.app/".to_owned(),
                linear.authorization().to_owned(),
            ));
        }
        if let Ok(jira) = trackers::configured(Tracker::Jira, env) {
            signed.push((format!("{}/", jira.base), jira.authorization().to_owned()));
        }
        Self(signed)
    }

    fn for_address(&self, url: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(start, _)| url.starts_with(start.as_str()))
            .map(|(_, authorization)| authorization.as_str())
    }
}

/// A picture of the web, kept while the window lives.
struct Fetched;

impl Asset for Fetched {
    type Source = (String, Option<String>);
    type Output = Option<Arc<Image>>;

    fn load(
        (url, authorization): Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        cx.background_executor()
            .spawn(async move { fetch(&url, authorization.as_deref()).map(Arc::new) })
    }
}

/// Tests reach only the stand-ins of this machine.
fn allowed(url: &str) -> bool {
    if cfg!(test) {
        url.starts_with("http://127.0.0.1:")
    } else {
        url.starts_with("https://") || url.starts_with("http://")
    }
}

fn fetch(url: &str, authorization: Option<&str>) -> Option<Image> {
    // What `curl` would read as more than one line of its configuration is no address.
    if !allowed(url) || url.contains(['"', '\\', '\n', '\r']) {
        return None;
    }
    let mut config = format!("url = \"{url}\"\n");
    if let Some(authorization) = authorization {
        if authorization.contains(['"', '\\', '\n', '\r']) {
            return None;
        }
        let _ = writeln!(config, "header = \"Authorization: {authorization}\"");
    }
    let limit = MAX_BYTES.to_string();
    let mut curl = Command::new("curl")
        .args(["-q", "--silent", "--fail", "--location", "--globoff"])
        .args(["--max-time", "20", "--max-filesize", &limit])
        .args(["--proto", "=http,https", "--proto-redir", "=http,https"])
        .args(["--user-agent", "orcxide", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    curl.stdin.take()?.write_all(config.as_bytes()).ok()?;
    let output = curl.wait_with_output().ok()?;
    if !output.status.success() || output.stdout.len() > MAX_BYTES {
        return None;
    }
    picture(output.stdout)
}

/// The picture that `bytes` are. An SVG that names other pictures is refused: it could name files of this machine.
fn picture(bytes: Vec<u8>) -> Option<Image> {
    let format = match bytes.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [0xff, 0xd8, ..] => ImageFormat::Jpeg,
        [b'G', b'I', b'F', b'8', ..] => ImageFormat::Gif,
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => ImageFormat::Webp,
        _ => {
            let text = std::str::from_utf8(&bytes).ok()?;
            let start = text.trim_start();
            let svg =
                start.starts_with("<svg") || (start.starts_with("<?xml") && text.contains("<svg"));
            if !svg || text.contains("image") {
                return None;
            }
            ImageFormat::Svg
        }
    };
    Some(Image::from_bytes(format, bytes))
}

/// The picture of an agent of the user, of the size of a mark; nothing while it is not there.
pub(super) fn agent_icon(url: &str) -> Img {
    let source = match held(url) {
        // An SVG in the address is judged as one of the web is.
        Some(image) => picture(image.bytes).map_or_else(
            || source("", &Signed::default()),
            |image| ImageSource::from(Arc::new(image)),
        ),
        None => source(url, &Signed::default()),
    };
    img(source).size_3p5().flex_none()
}

/// Where the picture that a text names comes from: the web, or the text itself.
fn source(url: &str, signed: &Signed) -> ImageSource {
    if let Some(image) = held(url) {
        return ImageSource::from(Arc::new(image));
    }
    let asked = (url.to_owned(), signed.for_address(url).map(str::to_owned));
    ImageSource::from(move |window: &mut Window, cx: &mut App| {
        let image = window.use_asset::<Fetched>(&asked, cx)??;
        image.use_render_image(window, cx).map(Ok)
    })
}

/// A line that is one picture, `![name](address)`, as it stands in the text of a Jira document.
pub(super) fn picture_line(line: &str, signed: &Signed) -> Option<AnyElement> {
    let (name, url) = line
        .strip_prefix("![")?
        .strip_suffix(')')?
        .split_once("](")?;
    let name = SharedString::from(name.to_owned());
    Some(
        img(source(url, signed))
            .max_w_full()
            .max_h(rems(24.))
            .with_fallback(move || div().child(name.clone()).into_any_element())
            .into_any_element(),
    )
}

/// Text that someone else wrote, as Markdown, where Orca shows only the link of a picture of the web. Only
/// addresses of the web are opened.
pub(super) fn untrusted(id: impl Into<ElementId>, text: &str) -> TextView {
    view(id, linked(text).into_owned(), Signed::default())
}

/// The description or a comment that Orca shows as a document, with its pictures.
pub(super) fn document(id: impl Into<ElementId>, text: &str, signed: &Signed) -> TextView {
    view(id, text.to_owned(), signed.clone())
}

fn view(id: impl Into<ElementId>, text: String, signed: Signed) -> TextView {
    TextView::markdown(id, text)
        .image_source(move |url| source(url, &signed))
        .on_link_click(|url, _, _, cx| {
            if url.starts_with("https://") || url.starts_with("http://") {
                cx.open_url(url);
            }
        })
}

/// `text` with each picture of the web made a link to it.
fn linked(text: &str) -> Cow<'_, str> {
    if !text.contains("![") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        let start = line.trim_start();
        if start.starts_with("```") || start.starts_with("~~~") {
            fenced = !fenced;
        }
        if fenced {
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        while let Some(at) = rest.find("![") {
            let (before, image) = rest.split_at(at);
            out.push_str(before);
            let parts = image[2..].split_once("](").and_then(|(alt, after)| {
                let (url, after) = after.split_once(')')?;
                Some((alt, url, after))
            });
            match parts {
                Some((alt, url, after)) if !url.starts_with("data:") => {
                    let shown = if alt.is_empty() { url } else { alt };
                    let _ = write!(out, "[{shown}]({url})");
                    rest = after;
                }
                _ => {
                    out.push_str("![");
                    rest = &image[2..];
                }
            }
        }
        out.push_str(rest);
    }
    Cow::Owned(out)
}

/// Where the avatar of `login` is, on the GitHub that `page` is on. A bot has no such picture.
pub(super) fn github_avatar(page: &str, login: &str) -> String {
    let login = login.trim();
    let named = !login.is_empty()
        && login
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let host = trackers::origin(page);
    match host {
        Some(origin) if named => format!("{origin}/{login}.png?size=64"),
        _ => String::new(),
    }
}

/// The letters that stand for a person who has no picture.
fn initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().collect();
    let letters = |word: &str, count| -> String {
        word.chars()
            .filter(|c| c.is_alphanumeric())
            .take(count)
            .collect()
    };
    let found: String = if parts.len() >= 2 {
        parts
            .iter()
            .map(|word| letters(word, 1))
            .filter(|letter| !letter.is_empty())
            .take(2)
            .collect()
    } else {
        letters(name.trim(), 2)
    };
    if found.is_empty() {
        "?".to_owned()
    } else {
        found.to_uppercase()
    }
}

/// `said` behind the picture of who it is of.
pub(super) fn by(url: &str, name: &str, said: impl IntoElement, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(avatar(url, name, cx))
        .child(said)
}

/// The round picture of a person, with their initials until it is there or when there is none.
pub(super) fn avatar(url: &str, name: &str, cx: &App) -> Div {
    let theme = cx.theme();
    let letters = initials(name);
    let (background, muted) = (theme.muted, theme.muted_foreground);
    let shown = move || {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(background)
            .text_color(muted)
            .text_size(rems(0.55))
            .child(letters.clone())
    };
    let size = rems(1.25);
    let circle = div().flex_none().size(size);
    if url.is_empty() {
        return circle.child(shown());
    }
    let waiting = shown.clone();
    circle.child(
        img(source(url, &Signed::default()))
            .size_full()
            .rounded_full()
            .with_loading(move || waiting().into_any_element())
            .with_fallback(move || shown().into_any_element()),
    )
}

#[cfg(test)]
mod tests {
    use super::{Signed, github_avatar, initials, linked, picture};

    #[test]
    fn a_picture_becomes_its_link_where_only_links_are_shown() {
        assert_eq!(
            linked("a ![shot](https://x/y.png) b"),
            "a [shot](https://x/y.png) b"
        );
        assert_eq!(
            linked("![](https://x/y.png)"),
            "[https://x/y.png](https://x/y.png)"
        );
        assert_eq!(
            linked("![a](data:image/png;base64,AA==)"),
            "![a](data:image/png;base64,AA==)"
        );
        assert_eq!(linked("```\n![a](b)\n```\n"), "```\n![a](b)\n```\n");
        assert_eq!(linked("![open"), "![open");
    }

    #[test]
    fn a_token_goes_only_to_its_own_address() {
        let signed = Signed::of(&|name| match name {
            "ORCXIDE_LINEAR_API_KEY" => Some("key".to_owned()),
            _ => None,
        });
        assert_eq!(
            signed.for_address("https://uploads.linear.app/a.png"),
            Some("key")
        );
        assert_eq!(
            signed.for_address("https://uploads.linear.app.example/a.png"),
            None
        );
        assert_eq!(
            signed.for_address("https://example.com/https://uploads.linear.app/"),
            None
        );
    }

    #[test]
    fn only_pictures_are_taken_and_no_svg_that_names_another() {
        assert!(picture(b"\x89PNG\r\n".to_vec()).is_some());
        assert!(picture(b"<svg></svg>".to_vec()).is_some());
        assert!(picture(b"<svg><image href=\"/etc/passwd\"/></svg>".to_vec()).is_none());
        assert!(picture(b"<html></html>".to_vec()).is_none());
    }

    #[test]
    fn a_person_without_a_picture_has_initials() {
        assert_eq!(initials("Ada Lovelace"), "AL");
        assert_eq!(initials("octocat"), "OC");
        assert_eq!(initials("🎉"), "?");
    }

    #[test]
    fn the_avatar_of_github_is_on_the_host_of_the_page() {
        assert_eq!(
            github_avatar("https://github.com/o/r/pull/1", "octo-cat"),
            "https://github.com/octo-cat.png?size=64"
        );
        assert_eq!(github_avatar("https://github.com/o/r/pull/1", "a[bot]"), "");
        assert_eq!(github_avatar("", "a"), "");
    }
}
