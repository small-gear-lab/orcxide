//! An image that is pasted or dropped into a field of GitHub is uploaded, and its place in the text is held
//! meanwhile.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! src/renderer/src/components/github/use-github-textarea-images.ts and use-github-image-uploads.ts.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::fs;
use std::io::Read as _;

use gpui_kit::component::input::{Paste, Textarea, TextareaState};
use gpui_kit::*;

use super::Workbench;
use crate::github::images::{self, Repository};
use crate::i18n::{tr, trf};

/// The name, kind and bytes of an image that is to be uploaded.
type Picture = (String, Option<&'static str>, Vec<u8>);

/// The images of what was copied. None where it holds text too: what a spreadsheet copies holds a picture of its
/// cells, and the text wins.
fn copied(item: &ClipboardItem) -> Vec<Picture> {
    if item.text().is_some_and(|text| !text.trim().is_empty()) {
        return Vec::new();
    }
    let mut pictures = Vec::new();
    for entry in item.entries() {
        match entry {
            ClipboardEntry::Image(image) => {
                let (name, kind) = match image.format {
                    ImageFormat::Png => ("image.png", Some("image/png")),
                    ImageFormat::Jpeg => ("image.jpg", Some("image/jpeg")),
                    ImageFormat::Gif => ("image.gif", Some("image/gif")),
                    ImageFormat::Webp => ("image.webp", Some("image/webp")),
                    ImageFormat::Svg => ("image.svg", Some("image/svg+xml")),
                    _ => ("image", None),
                };
                pictures.push((name.to_owned(), kind, image.bytes.clone()));
            }
            ClipboardEntry::ExternalPaths(paths) => pictures.extend(of_files(paths)),
            ClipboardEntry::String(_) => {}
        }
    }
    pictures
}

/// The files that are images, with no more of each than tells that it is too large.
fn of_files(paths: &ExternalPaths) -> Vec<Picture> {
    let read = |path: &std::path::PathBuf| {
        let name = path.file_name()?.to_str()?.to_owned();
        let kind = images::kind_of(&name)?;
        let mut bytes = Vec::new();
        let limit = u64::try_from(images::MAX_BYTES).ok()? + 1;
        let file = fs::File::open(path).ok()?;
        file.take(limit).read_to_end(&mut bytes).ok()?;
        Some((name, Some(kind), bytes))
    };
    paths.paths().iter().filter_map(read).collect()
}

/// A name as the words of a Markdown image.
fn label(name: &str) -> String {
    name.replace(['\r', '\n'], " ")
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

/// What holds the place of an image that is on its way.
fn holder(name: &str) -> String {
    format!("![Uploading {}…]()", label(name))
}

/// `text` without the places of the images that are on their way, which are not sent.
pub(super) fn without_holders(text: &str) -> String {
    let mut kept = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("![Uploading ") {
        let Some(end) = rest[at..].find("…]()") else {
            break;
        };
        kept.push_str(&rest[..at]);
        rest = &rest[at + end + "…]()".len()..];
    }
    kept.push_str(rest);
    kept
}

impl Workbench {
    /// A field of text of GitHub, which images can be pasted and dropped into.
    pub(super) fn github_field(
        &self,
        input: &Entity<TextareaState>,
        repository: Option<Repository>,
        cx: &Context<Self>,
    ) -> Div {
        let (pasted, dropped) = (input.clone(), input.clone());
        let of_dropped = repository.clone();
        let mentioned = repository.clone();
        let field = div()
            .capture_action(cx.listener(move |this, _: &Paste, window, cx| {
                let pictures = cx
                    .read_from_clipboard()
                    .map_or_default(|item| copied(&item));
                if !pictures.is_empty() {
                    cx.stop_propagation();
                    this.attach_pictures(&pasted, repository.as_ref(), pictures, window, cx);
                }
            }))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                let pictures = of_files(paths);
                this.attach_pictures(&dropped, of_dropped.as_ref(), pictures, window, cx);
            }))
            .child(Textarea::new(input));
        match mentioned {
            Some(repository) => self.with_mentions(field, input, &repository, cx),
            None => field,
        }
    }

    fn attach_pictures(
        &mut self,
        input: &Entity<TextareaState>,
        repository: Option<&Repository>,
        pictures: Vec<Picture>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (name, kind, bytes) in pictures {
            let held = holder(&name);
            input.update(cx, |input, cx| input.replace(held.clone(), window, cx));
            let gh = self.gh_at(std::env::temp_dir());
            let repository = repository.cloned();
            let file = name.clone();
            let posted = cx.background_executor().spawn(async move {
                images::upload(&gh, repository.as_ref(), &file, kind, &bytes)
            });
            self.review.uploading += 1;
            // The field may be gone when the answer comes.
            let input = input.downgrade();
            cx.spawn_in(window, async move |this, cx| {
                let posted = posted.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.review.uploading = this.review.uploading.saturating_sub(1);
                    let written = match &posted {
                        Ok(url) => format!("![{}](<{url}>)", label(&name)),
                        Err(error) => {
                            this.sidebar
                                .report(trf("Could not attach image: {}", &[error]));
                            String::new()
                        }
                    };
                    let _ = input.update(cx, |input, cx| {
                        // Taken out by hand meanwhile: there is nothing to put it in.
                        let Some(at) = input.value().find(&held) else {
                            return;
                        };
                        let cursor = input.cursor();
                        input.set_selected_range(at..at + held.len(), cx);
                        input.replace(written.clone(), window, cx);
                        if cursor >= at + held.len() {
                            let moved = cursor - held.len() + written.len();
                            input.set_selected_range(moved..moved, cx);
                        }
                    });
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// True while an image is on its way, which is said: what would be sent does not hold it yet.
    pub(super) fn waits_for_images(&mut self, cx: &mut Context<Self>) -> bool {
        let waits = self.review.uploading > 0;
        if waits {
            self.tell(
                tr("Wait for images to finish uploading, then send again."),
                cx,
            );
        }
        waits
    }
}

#[cfg(test)]
mod tests {
    use super::{holder, without_holders};

    #[test]
    fn the_places_of_images_on_their_way_are_not_sent() {
        let text = format!("a {} b {} c", holder("x.png"), holder("y [1].png"));
        assert_eq!(without_holders(&text), "a  b  c");
        assert_eq!(without_holders("![Uploading …"), "![Uploading …");
    }
}
