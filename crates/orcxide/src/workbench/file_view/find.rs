// The bar that searches a PDF, what it says and how it is stepped through, follows Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/editor/pdf/PdfFind.tsx
//   src/renderer/src/components/editor/pdf/PdfViewer.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Find in a PDF. Its pages are pictures, so where its words are is asked of `pdftotext` of poppler, and what is
//! found is marked over the pictures.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;

use super::super::Workbench;
use super::{Content, Zoom, ZoomOf};
use crate::i18n::{tr, trf};
use crate::workbench::diff::PageSizes;

/// The pixels of a point of a page, at the size the page is shown at unscaled.
const POINT: f32 = 96.0 / 72.0;
/// What is between two pages.
pub(super) const BETWEEN: f32 = 8.0;

/// A rectangle on a page, in points from its top left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Area {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

impl Area {
    /// Where it is over the picture of its page that is shown at `scale`.
    pub(super) fn mark(self, scale: f32, color: Hsla) -> Div {
        let at = |points: f32| px(points * POINT * scale);
        div()
            .absolute()
            .left(at(self.left))
            .top(at(self.top))
            .w(at(self.width))
            .h(at(self.height))
            .bg(color)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Word {
    text: String,
    area: Area,
}

/// One place where what is sought stands: its page, and a rectangle for each word it touches.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Hit {
    pub(super) page: usize,
    pub(super) areas: Vec<Area>,
}

/// The words of each page, from what `pdftotext -bbox` writes.
fn words(xhtml: &str) -> Vec<Vec<Word>> {
    let mut pages: Vec<Vec<Word>> = Vec::new();
    for line in xhtml.lines().map(str::trim) {
        if line.starts_with("<page ") {
            pages.push(Vec::new());
            continue;
        }
        let Some((tag, rest)) = line.strip_prefix("<word ").and_then(|l| l.split_once('>')) else {
            continue;
        };
        let number = |name: &str| -> Option<f32> {
            let (_, rest) = tag.split_once(&format!("{name}=\""))?;
            rest.split_once('"')?.0.parse().ok()
        };
        let (Some(left), Some(top), Some(right), Some(bottom), Some(page)) = (
            number("xMin"),
            number("yMin"),
            number("xMax"),
            number("yMax"),
            pages.last_mut(),
        ) else {
            continue;
        };
        let text = rest.strip_suffix("</word>").unwrap_or(rest);
        page.push(Word {
            text: unescaped(text),
            area: Area {
                left,
                top,
                width: right - left,
                height: bottom - top,
            },
        });
    }
    pages
}

fn unescaped(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// A character without regard to case, as one character, so that places stay what they are.
fn folded(character: char) -> char {
    character.to_lowercase().next().unwrap_or(character)
}

/// Every place where `sought` stands in the pages, from the first. The words of a page are read one after the other
/// with a space between them.
pub(super) fn hits(pages: &[Vec<Word>], sought: &str) -> Vec<Hit> {
    let sought: Vec<char> = sought.chars().map(folded).collect();
    if sought.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for (page, words) in pages.iter().enumerate() {
        let mut text = Vec::new();
        // The word of each character, and its place in it; none for a space between words.
        let mut of = Vec::new();
        for (word, each) in words.iter().enumerate() {
            if word > 0 {
                text.push(' ');
                of.push(None);
            }
            for (place, character) in each.text.chars().enumerate() {
                text.push(folded(character));
                of.push(Some((word, place)));
            }
        }
        let mut at = 0;
        while at + sought.len() <= text.len() {
            if text[at..at + sought.len()] != sought[..] {
                at += 1;
                continue;
            }
            // The first and last place of each word that is touched.
            let mut touched: Vec<(usize, usize, usize)> = Vec::new();
            for &(word, place) in of[at..at + sought.len()].iter().flatten() {
                match touched.last_mut() {
                    Some(last) if last.0 == word => last.2 = place,
                    _ => touched.push((word, place, place)),
                }
            }
            let areas = touched
                .into_iter()
                .map(|(word, from, to)| part(&words[word], from, to))
                .collect();
            found.push(Hit { page, areas });
            at += sought.len();
        }
    }
    found
}

/// The rectangle of the characters `from` to `to` of a word, as if each were as wide as the others.
fn part(word: &Word, from: usize, to: usize) -> Area {
    let count = |n: usize| f32::from(u16::try_from(n).unwrap_or(u16::MAX));
    let each = word.area.width / count(word.text.chars().count().max(1));
    Area {
        left: count(from).mul_add(each, word.area.left),
        width: count(to - from + 1) * each,
        ..word.area
    }
}

/// The words of the pages of `file`.
fn read(program: &OsStr, file: &Path) -> Result<Vec<Vec<Word>>, String> {
    let output = Command::new(program)
        .args(["-bbox", "-enc", "UTF-8"])
        .arg(file)
        .arg("-")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => {
                tr("Searching a PDF needs pdftotext of poppler-utils, which is not installed")
                    .to_owned()
            }
            _ => error.to_string(),
        })?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(words(&String::from_utf8_lossy(&output.stdout)))
}

pub(in crate::workbench) struct Find {
    /// The PDF whose words are sought.
    path: PathBuf,
    input: Entity<InputState>,
    /// Not there until they were read.
    words: Option<Result<Vec<Vec<Word>>, String>>,
    pub(super) hits: Vec<Hit>,
    pub(super) at: usize,
    /// What `hits` are of; nothing before the words were searched.
    sought: Option<String>,
    _events: Subscription,
}

impl Find {
    /// What stands beside the field.
    fn said(&self, cx: &App) -> Option<String> {
        match &self.words {
            Some(Err(why)) => Some(why.clone()),
            _ if self.input.read(cx).value().is_empty() => None,
            None => None,
            Some(Ok(_)) if self.hits.is_empty() => Some(tr("No matches").to_owned()),
            Some(Ok(_)) => Some(trf(
                "{} of {}",
                &[&(self.at + 1).to_string(), &self.hits.len().to_string()],
            )),
        }
    }
}

impl Workbench {
    /// Where the bar of a PDF is kept: with its tab, or with its side of a diff.
    fn find_slot(&mut self, of: ZoomOf) -> Option<&mut Option<Find>> {
        match of {
            ZoomOf::File => self.file_mut().map(|file| &mut file.find),
            ZoomOf::Side(side) => self.diff.finds.get_mut(side),
            ZoomOf::Lightbox => None,
        }
    }

    fn find_of(&self, of: ZoomOf) -> Option<&Find> {
        match of {
            ZoomOf::File => self.file()?.find.as_ref(),
            ZoomOf::Side(side) => self.diff.finds.get(side)?.as_ref(),
            ZoomOf::Lightbox => None,
        }
    }

    /// The PDF, its pages and how they are shown.
    fn pdf_of(&self, of: ZoomOf) -> Option<(&Path, &PageSizes, &Zoom)> {
        match of {
            ZoomOf::File => {
                let file = self.file()?;
                let Content::Pages(pages) = &file.content else {
                    return None;
                };
                Some((&file.path, pages, &file.zoom))
            }
            ZoomOf::Side(side) => {
                let (source, pages) = self.side_pdf(side)?;
                Some((source, pages, self.diff.zooms.get(side)?))
            }
            ZoomOf::Lightbox => None,
        }
    }

    /// Open the bar of the PDF that is shown, or take what is typed back to it.
    pub(in crate::workbench) fn open_pdf_find(
        &mut self,
        of: ZoomOf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.pdf_of(of).map(|pdf| pdf.0.to_owned()) else {
            return;
        };
        if self.find_of(of).is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find in page...")));
            let events =
                cx.subscribe_in(&input, window, move |this, _, event, _, cx| match event {
                    InputEvent::Change => this.pdf_sought(of, cx),
                    InputEvent::PressEnter { shift, .. } => this.pdf_step(of, !*shift, cx),
                    _ => {}
                });
            let sought = path.clone();
            let reading = cx.background_spawn({
                let path = path.clone();
                async move { read("pdftotext".as_ref(), &path) }
            });
            cx.spawn(async move |this, cx| {
                let words = reading.await;
                // Fails only when the window is gone.
                let _ = this.update(cx, |this, cx| {
                    // Another tab may be shown by now.
                    let found = match of {
                        ZoomOf::File => (this.files.iter_mut())
                            .filter_map(|file| file.find.as_mut())
                            .find(|find| find.path == sought),
                        _ => (this.find_slot(of).and_then(Option::as_mut))
                            .filter(|find| find.path == sought),
                    };
                    if let Some(find) = found {
                        find.words = Some(words);
                        this.pdf_sought(of, cx);
                    }
                });
            })
            .detach();
            if let Some(slot) = self.find_slot(of) {
                *slot = Some(Find {
                    path,
                    input,
                    words: None,
                    hits: Vec::new(),
                    at: 0,
                    sought: None,
                    _events: events,
                });
            }
        }
        if let Some(find) = self.find_of(of) {
            find.input.update(cx, |input, cx| {
                input.focus(window, cx);
                let all = input.value().len();
                input.set_selected_range(0..all, cx);
            });
        }
        cx.notify();
    }

    fn close_pdf_find(&mut self, of: ZoomOf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(slot) = self.find_slot(of) {
            *slot = None;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Search for what the field says now, and bring the first match into view.
    fn pdf_sought(&mut self, of: ZoomOf, cx: &mut Context<Self>) {
        let Some(find) = self.find_slot(of).and_then(Option::as_mut) else {
            return;
        };
        let sought = find.input.read(cx).value().to_string();
        // The field also tells of a change when Enter is pressed in it, which must not start over.
        if find.sought.as_deref() == Some(&sought) {
            return;
        }
        find.sought = find.words.is_some().then(|| sought.clone());
        find.hits = match &find.words {
            Some(Ok(words)) => hits(words, &sought),
            _ => Vec::new(),
        };
        find.at = 0;
        self.pdf_show(of, cx);
    }

    fn pdf_step(&mut self, of: ZoomOf, forward: bool, cx: &mut Context<Self>) {
        let Some(find) = self.find_slot(of).and_then(Option::as_mut) else {
            return;
        };
        let count = find.hits.len();
        if count == 0 {
            return;
        }
        find.at = (find.at + if forward { 1 } else { count - 1 }) % count;
        self.pdf_show(of, cx);
    }

    /// Scroll the pages so that the current match is in the middle.
    fn pdf_show(&self, of: ZoomOf, cx: &mut Context<Self>) {
        cx.notify();
        let (Some((_, pages, zoom)), Some(find)) = (self.pdf_of(of), self.find_of(of)) else {
            return;
        };
        let Some(hit) = find.hits.get(find.at) else {
            return;
        };
        let (Some(area), Some(page)) = (hit.areas.first(), pages.get(hit.page)) else {
            return;
        };
        let widths: Vec<f32> = pages.iter().map(|page| page.1.0).collect();
        let scale = zoom.scale_of(&widths);
        let above: f32 = pages
            .iter()
            .take(hit.page)
            .map(|page| page.1.1.mul_add(scale, BETWEEN))
            .sum();
        let (room_width, room_height) = zoom.room();
        let widest = widths.iter().copied().fold(0.0, f32::max) * scale;
        let column = widest.max(room_width);
        let left = (area.left * POINT).mul_add(scale, page.1.0.mul_add(-scale, column) / 2.0);
        let top = (area.top * POINT).mul_add(scale, above);
        // The scroll handle keeps it within what there is to scroll.
        zoom.scroll.set_offset(point(
            px((room_width / 2.0 - left).min(0.0)),
            px((room_height / 2.0 - top).min(0.0)),
        ));
    }

    /// The bar over the pages, while it is open.
    pub(super) fn pdf_find_bar(find: Option<&Find>, of: ZoomOf, cx: &Context<Self>) -> Option<Div> {
        let find = find?;
        let button = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tr(label))
        };
        let none = find.hits.is_empty();
        Some(
            div()
                .absolute()
                .top_2()
                .right_2()
                .w(px(300.0))
                .max_w_full()
                .occlude()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .shadow_md()
                .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_pdf_find(of, window, cx);
                    }
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&find.input).small().appearance(false)),
                )
                .children(find.said(cx).map(|said| {
                    div()
                        .max_w_32()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(said)
                }))
                .child(
                    button("pdf-previous", IconName::ChevronUp, "Previous match")
                        .disabled(none)
                        .on_click(cx.listener(move |this, _, _, cx| this.pdf_step(of, false, cx))),
                )
                .child(
                    button("pdf-next", IconName::ChevronDown, "Next match")
                        .disabled(none)
                        .on_click(cx.listener(move |this, _, _, cx| this.pdf_step(of, true, cx))),
                )
                .child(div().flex_none().w_px().h_4().bg(cx.theme().border))
                .child(
                    button("pdf-close", IconName::X, "Close").on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.close_pdf_find(of, window, cx);
                        },
                    )),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{hits, read, words};

    const PAGES: &str = r#"<doc>
  <page width="612.000000" height="792.000000">
    <word xMin="10.0" yMin="20.0" xMax="50.0" yMax="30.0">Alpha</word>
    <word xMin="60.0" yMin="20.0" xMax="90.0" yMax="30.0">&amp;beta</word>
  </page>
  <page width="612.000000" height="792.000000">
    <word xMin="0.0" yMin="0.0" xMax="50.0" yMax="10.0">alpha</word>
  </page>
</doc>"#;

    #[test]
    fn matches_are_found_across_words_and_pages_without_regard_to_case() {
        let pages = words(PAGES);
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0][1].text, "&beta");
        let found = hits(&pages, "ALPHA");
        assert_eq!(found.iter().map(|h| h.page).collect::<Vec<_>>(), [0, 1]);
        let across = hits(&pages, "ha &b");
        assert_eq!(across.len(), 1);
        // Two of the five letters of the first word, and two of the five of the second.
        let [first, second] = across[0].areas[..] else {
            panic!("two words");
        };
        assert!((first.left - 34.0).abs() < 1e-3 && (first.width - 16.0).abs() < 1e-3);
        assert!((second.left - 60.0).abs() < 1e-3 && (second.width - 12.0).abs() < 1e-3);
        assert_eq!(hits(&pages, "").len(), 0);
        assert_eq!(hits(&pages, "gamma").len(), 0);
    }

    #[test]
    fn a_missing_pdftotext_is_said() {
        let missing = read("/nowhere/pdftotext".as_ref(), Path::new("/a.pdf"));
        assert!(missing.expect_err("missing").contains("poppler"));
    }
}
