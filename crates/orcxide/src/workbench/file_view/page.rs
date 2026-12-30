// The preview of a HTML file as a page follows Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/browser-pane/workspace-doc/HtmlDocPreview.tsx
//   src/main/browser/document-preview/doc-preview-protocol.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A HTML file is looked at as the page that a browser draws of it, with the style sheets and pictures that lie in
//! its workspace. The page is untrusted: the browser that draws it runs no script and reaches nothing.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use gpui_kit::component::text::TextView;
use gpui_kit::*;

use super::{browser, preview};
use crate::browser::visual::snapshot;
use crate::workbench::chat::visuals::Visuals;

/// The most that is read into one page.
const MOST: u64 = 8 * 1024 * 1024;
/// What the page may load: what was put into it, and nothing else.
const HEAD: &str = "<!doctype html><meta charset=\"utf-8\">\n\
    <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; style-src \
    'unsafe-inline' data:\">\n<style>:root{color-scheme:light}html{background:#fff}</style>\n";

/// The value of `name` in the tag `tag`, and where it stands in it.
fn attribute(tag: &str, name: &str) -> Option<(usize, usize)> {
    let lower = tag.to_ascii_lowercase();
    let found = lower.match_indices(name).find(|(at, _)| {
        let before = lower[..*at].chars().next_back();
        let after = lower[at + name.len()..].trim_start();
        before.is_some_and(char::is_whitespace) && after.starts_with('=')
    })?;
    let after = found.0 + name.len();
    let start = after + lower[after..].find('=')? + 1;
    let start = start + (lower[start..].len() - lower[start..].trim_start().len());
    let quote = lower[start..].chars().next()?;
    if quote == '"' || quote == '\'' {
        let length = lower[start + 1..].find(quote)?;
        return Some((start + 1, start + 1 + length));
    }
    let length = lower[start..]
        .find(|c: char| c.is_whitespace() || c == '>')
        .unwrap_or(lower.len() - start);
    Some((start, start + length))
}

/// The file that `address` of a page in `directory` names, when it lies in `root`, also after links are followed.
fn inside(root: &Path, directory: &Path, address: &str) -> Option<PathBuf> {
    if address.starts_with("data:") || address.starts_with('#') {
        return None;
    }
    // An address from the root of the site is one from the root of the workspace.
    let file = match address.strip_prefix('/') {
        Some(rest) if !address.starts_with("//") => preview::named_file(root, rest)?,
        _ => preview::named_file(directory, address)?,
    };
    let file = file.canonicalize().ok()?;
    let held = file.starts_with(root.canonicalize().ok()?) && file.metadata().ok()?.len() <= MOST;
    held.then_some(file)
}

fn kind(file: &Path) -> &'static str {
    let extension = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "css" => "text/css",
        _ => "application/octet-stream",
    }
}

/// `html` with the style sheets and pictures of the workspace at `root` put into it, and without what would send
/// the drawing elsewhere.
fn with_files(html: &str, root: &Path, directory: &Path) -> String {
    let mut page = HEAD.to_owned();
    let mut rest = html;
    let mut read = 0_u64;
    while let Some(start) = rest.find('<') {
        page.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find('>') else {
            break;
        };
        let tag = &rest[..=end];
        rest = &rest[end + 1..];
        let lower = tag.to_ascii_lowercase();
        if lower.starts_with("<meta") && lower.contains("refresh") {
            continue;
        }
        let named = if lower.starts_with("<img") {
            attribute(tag, "src")
        } else if lower.starts_with("<link") && lower.contains("stylesheet") {
            attribute(tag, "href")
        } else {
            None
        };
        let found = named.and_then(|(from, to)| {
            let file = inside(root, directory, &tag[from..to])?;
            read = read.saturating_add(file.metadata().ok()?.len());
            (read <= MOST).then_some(())?;
            let data = base64::engine::general_purpose::STANDARD.encode(std::fs::read(&file).ok()?);
            Some(format!(
                "{}data:{};base64,{data}{}",
                &tag[..from],
                kind(&file),
                &tag[to..]
            ))
        });
        page.push_str(found.as_deref().unwrap_or(tag));
    }
    page.push_str(rest);
    page
}

enum Drawn {
    Coming,
    Page(Arc<RenderImage>),
    Unavailable,
}

struct Shown {
    /// The width and the text that were drawn for.
    of: (u32, String),
    drawn: Drawn,
}

/// The preview of one HTML file.
#[derive(IntoElement)]
pub(super) struct Page {
    pub(super) id: u64,
    pub(super) text: String,
    pub(super) path: PathBuf,
    pub(super) root: PathBuf,
}

fn draw(
    state: &Entity<Shown>,
    page: (&str, &Path, &Path),
    width: u32,
    window: &Window,
    cx: &mut App,
) {
    let Some(visuals) = cx.try_global::<Visuals>().cloned() else {
        state.update(cx, |shown, cx| {
            shown.drawn = Drawn::Unavailable;
            cx.notify();
        });
        return;
    };
    let (text, root, directory) = (page.0.to_owned(), page.1.to_owned(), page.2.to_owned());
    state.update(cx, |shown, _| {
        shown.of = (width, text.clone());
    });
    let scale = window.scale_factor();
    let program = visuals.browser.clone().or_else(browser);
    let profile = visuals.preview_profile();
    let drawing = cx.background_spawn(async move {
        let document = with_files(&text, &root, &directory);
        snapshot(&profile, program.as_deref(), &document, (width, scale))
    });
    let state = state.downgrade();
    cx.spawn(async move |cx| {
        let drawing = drawing.await;
        let _ = state.update(cx, |shown, cx| {
            shown.drawn = drawing.map_or(Drawn::Unavailable, |pixels| {
                Drawn::Page(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
            });
            cx.notify();
        });
    })
    .detach();
}

impl RenderOnce for Page {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            text,
            path,
            root,
        } = self;
        let state = window.use_keyed_state(("html-file", id), cx, |_, _| Shown {
            of: (0, String::new()),
            drawn: Drawn::Coming,
        });
        let directory = path.parent().map_or_default(Path::to_path_buf);
        let body = match &state.read(cx).drawn {
            // A page is written for white.
            Drawn::Page(picture) => div()
                .bg(rgb(0x00ff_ffff))
                .child(img(picture.clone()).w_full())
                .into_any_element(),
            // Without a browser the text of the page is still set as far as that goes.
            Drawn::Unavailable => {
                let from = directory.clone();
                TextView::html(("preview", id), text.clone())
                    .image_source(move |uri| preview::picture(&from, uri))
                    .into_any_element()
            }
            Drawn::Coming => div().into_any_element(),
        };
        // The page is drawn once its width is known, and anew when that or the text changes.
        let measure = canvas(
            move |bounds, window, cx| {
                // A width in whole pixels of a page, far below the range of the type.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let width = f32::from(bounds.size.width).round() as u32;
                let of = &state.read(cx).of;
                if width > 0 && (of.0 != width || of.1 != text) {
                    window.defer(cx, move |window, cx| {
                        draw(&state, (&text, &root, &directory), width, window, cx);
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .id(("file-body", id))
            .debug_selector(|| "html-file-page".to_owned())
            .relative()
            .size_full()
            .overflow_y_scroll()
            .child(measure)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::with_files;

    #[test]
    fn a_page_gets_the_files_of_its_workspace_and_none_from_outside() {
        let root = std::env::temp_dir().join(format!("orcxide-html-page-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let site = root.join("workspace/site");
        std::fs::create_dir_all(&site).expect("directory");
        std::fs::write(site.join("a.css"), "p{color:red}").expect("css");
        std::fs::write(root.join("secret.png"), "secret").expect("outside");
        std::os::unix::fs::symlink(root.join("secret.png"), site.join("link.png")).expect("link");
        let html = "<meta http-equiv=refresh content='0;url=x'><link rel=\"stylesheet\" href=\"a.css\">\
                    <img src='../../secret.png'><img src='link.png'><img src=\"/site/a.css\">";
        let page = with_files(html, &root.join("workspace"), &site);
        assert!(!page.contains("refresh"), "{page}");
        assert!(page.contains("href=\"data:text/css;base64,"), "{page}");
        assert!(page.contains("<img src=\"data:text/css;base64,"), "{page}");
        assert!(page.contains("src='../../secret.png'"), "{page}");
        assert!(page.contains("src='link.png'"), "{page}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
