//! The context menu of the page.
//!
//! The items are ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/browser-pane/assemble-chrome/context-menu/browser-page-context-menu-items.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Ask, At, Came};
use crate::browser::Session;
use crate::browser::context::Under;
use crate::browser::downloads::{Download, State, save};
use crate::browser::links::web;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// What the menu asks of the page.
#[derive(Debug, PartialEq)]
pub(super) enum Wanted {
    At(f32, f32),
    Edit(&'static str),
    SaveImage(String),
    CopyImage(String),
    Inspect,
    /// Close the developer tools that are docked to a tab.
    CloseTools(String),
    /// Move the developer tools from the dock to a tab of their own.
    ToolsInTab,
}

/// The menu that is shown, where it was asked for.
pub(super) struct Menu {
    at: Point<Pixels>,
    under: Under,
}

/// What an item of the menu does.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    Line,
    /// Look for what is selected, with the engine of the address bar.
    Search(String),
    OpenLink(String),
    Outside(String),
    Copy(String),
    Image(String),
    SaveImage(String),
    CopyImage(String),
    Edit(&'static str),
    Cut,
    CopySelection,
    Paste,
    Back,
    Forward,
    Reload,
    Inspect,
}

/// The items of a menu, with their words.
fn items(under: &Under) -> Vec<(&'static str, Item)> {
    let mut sections: Vec<Vec<(&'static str, Item)>> = Vec::new();
    let link = &under.link;
    if !link.is_empty() {
        let mut section = Vec::new();
        // An address of a script or of another program is only copied.
        if web(link) || link.starts_with("file:") {
            section.push(("Open Link In Orcxide Browser", Item::OpenLink(link.clone())));
        }
        if web(link) {
            section.push(("Open Link In Default Browser", Item::Outside(link.clone())));
        }
        section.push(("Copy Link Address", Item::Copy(link.clone())));
        sections.push(section);
    }
    let image = &under.image;
    if !image.is_empty() {
        sections.push(vec![
            ("Open Image in New Tab", Item::Image(image.clone())),
            ("Save Image", Item::SaveImage(image.clone())),
            ("Copy Image", Item::CopyImage(image.clone())),
            ("Copy Image Address", Item::Copy(image.clone())),
        ]);
    }
    if under.editable {
        sections.push(vec![
            ("Undo", Item::Edit("undo")),
            ("Redo", Item::Edit("redo")),
        ]);
        sections.push(vec![
            ("Cut", Item::Cut),
            ("Copy", Item::CopySelection),
            ("Paste", Item::Paste),
            // What is pasted is plain text here already.
            ("Paste as Plain Text", Item::Paste),
            ("Select All", Item::Edit("selectAll")),
        ]);
    } else if !under.selection.is_empty() {
        sections.push(vec![("Copy", Item::CopySelection)]);
    }
    if !under.selection.trim().is_empty() {
        sections.push(vec![(
            "Search for Selection",
            Item::Search(under.selection.trim().to_owned()),
        )]);
    }
    let mut page = vec![
        ("Back", Item::Back),
        ("Forward", Item::Forward),
        ("Reload", Item::Reload),
    ];
    if web(&under.url) {
        page.push((
            "Open Page In Default Browser",
            Item::Outside(under.url.clone()),
        ));
    }
    page.push(("Copy Page URL", Item::Copy(under.url.clone())));
    sections.push(page);
    sections.push(vec![("Inspect", Item::Inspect)]);
    sections.join(&("", Item::Line))
}

/// What is selected, as the item that searches for it names it.
fn shortened(selection: &str) -> String {
    let one_line = selection.split_whitespace().collect::<Vec<_>>().join(" ");
    match one_line.char_indices().nth(31) {
        Some((at, _)) if one_line.chars().count() > 32 => format!("{}…", &one_line[..at]),
        _ => one_line,
    }
}

/// The kind of a picture, from how it starts.
fn format(bytes: &[u8]) -> Option<ImageFormat> {
    let kinds: [(&[u8], ImageFormat); 4] = [
        (b"\x89PNG", ImageFormat::Png),
        (b"\xff\xd8\xff", ImageFormat::Jpeg),
        (b"GIF8", ImageFormat::Gif),
        (b"BM", ImageFormat::Bmp),
    ];
    if let Some((_, kind)) = kinds.iter().find(|(start, _)| bytes.starts_with(start)) {
        return Some(*kind);
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some(ImageFormat::Webp);
    }
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]);
    text.contains("<svg").then_some(ImageFormat::Svg)
}

/// What the file of a saved picture is called, from where it comes.
fn image_name(url: &str, bytes: &[u8]) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let last = path.rsplit('/').next().unwrap_or_default();
    if !url.starts_with("data:") && !last.is_empty() {
        return last.to_owned();
    }
    let extension = match format(bytes) {
        Some(ImageFormat::Png) => "png",
        Some(ImageFormat::Jpeg) => "jpg",
        Some(ImageFormat::Gif) => "gif",
        Some(ImageFormat::Webp) => "webp",
        Some(ImageFormat::Svg) => "svg",
        _ => "bin",
    };
    format!("image.{extension}")
}

/// Save a picture as a download is saved: under a name that no file has.
fn save_image(url: &str, bytes: &[u8], into: &Path) -> Result<Download, String> {
    let said = |error: std::io::Error| error.to_string();
    std::fs::create_dir_all(into).map_err(said)?;
    let partial = into.join(format!(".orcxide-image-{}", std::process::id()));
    std::fs::write(&partial, bytes).map_err(said)?;
    let saved = save(&partial, into, &image_name(url, bytes))?;
    let name = saved.file_name().unwrap_or_default().to_string_lossy();
    let size = bytes.len() as u64;
    Ok(Download {
        id: saved.to_string_lossy().into_owned(),
        name: name.into_owned(),
        origin: String::new(),
        received: size,
        total: size,
        state: State::Done(saved),
    })
}

/// Do what the menu asked of the page.
pub(super) fn carry_out(
    page: &mut Session,
    what: Wanted,
    at: &At<'_>,
    came: &mut Came,
) -> Result<(), String> {
    match what {
        Wanted::At(x, y) => came.menu = page.right_click(x, y)?,
        Wanted::Edit(command) => page.edit(command)?,
        Wanted::SaveImage(url) => {
            let bytes = page.image(&url)?;
            at.listening
                .downloading
                .keep(|into| save_image(&url, &bytes, into))?;
        }
        Wanted::CopyImage(url) => came.image = Some(page.image(&url)?),
        Wanted::Inspect => {
            came.tools = page.dock_tools()?;
            // In a tab, where they cannot be docked.
            if came.tools.is_none() {
                super::make_ready(page, at)?;
                at.listening.to(page, at.profile);
            }
        }
        Wanted::CloseTools(tab) => page.close_tools(&tab)?,
        Wanted::ToolsInTab => {
            page.inspect()?;
            super::make_ready(page, at)?;
            at.listening.to(page, at.profile);
        }
    }
    Ok(())
}

impl Workbench {
    /// Show the menu that the page was asked about.
    pub(super) fn show_page_menu(&mut self, under: Under, cx: &mut Context<Self>) {
        let at = self.browser.menu_at;
        self.browser.menu = Some(Menu { at, under });
        cx.notify();
    }

    /// Ask the page what a press of the right button at a point of the window is on.
    pub(super) fn ask_for_menu(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.browser.picture.is_none() || self.open_dialog().is_some() {
            return;
        }
        let (x, y) = self.on_page(at);
        self.browser.menu_at = at;
        if let Some(fields) = &self.browser.fields {
            fields.page.focus(window, cx);
        }
        self.browse(Ask::Context(Wanted::At(x, y)), window, cx);
    }

    pub(super) fn close_page_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let shown = self.browser.menu.take().is_some();
        if shown {
            cx.notify();
        }
        shown
    }

    /// Put a picture of the page on the clipboard.
    pub(super) fn copy_page_image(&mut self, bytes: Vec<u8>, cx: &Context<Self>) {
        match format(&bytes) {
            Some(format) => {
                let image = Image::from_bytes(format, bytes);
                cx.write_to_clipboard(ClipboardItem::new_image(&image));
            }
            None => self.browser.said = Some(tr("Couldn't copy the image").into()),
        }
    }

    fn choose_page_item(&mut self, item: Item, window: &Window, cx: &mut Context<Self>) {
        self.close_page_menu(cx);
        let what = match item {
            Item::Line => return,
            Item::Search(selection) => {
                let config = self.browser_config().unwrap_or_default();
                let url = config
                    .search_engine
                    .search_with(&selection, &config.kagi_session_link);
                self.browse(Ask::NewTab, window, cx);
                Ask::Open(url)
            }
            Item::Outside(url) => {
                if let Some(url) = self.outside_url(&url) {
                    cx.open_url(&url);
                }
                return;
            }
            Item::Copy(text) => return cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Item::OpenLink(url) | Item::Image(url) => {
                self.browse(Ask::NewTab, window, cx);
                Ask::Open(url)
            }
            Item::SaveImage(url) => Ask::Context(Wanted::SaveImage(url)),
            Item::CopyImage(url) => Ask::Context(Wanted::CopyImage(url)),
            Item::Edit(command) => Ask::Context(Wanted::Edit(command)),
            Item::Cut => Ask::Copy { cut: true },
            Item::CopySelection => Ask::Copy { cut: false },
            Item::Paste => match cx.read_from_clipboard().and_then(|item| item.text()) {
                Some(text) => Ask::Insert(text),
                None => return,
            },
            Item::Back => Ask::Back,
            Item::Forward => Ask::Forward,
            Item::Reload => Ask::Reload,
            Item::Inspect => Ask::Context(Wanted::Inspect),
        };
        self.browse(what, window, cx);
    }

    pub(super) fn page_menu(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let menu = self.browser.menu.as_ref()?;
        let theme = cx.theme();
        let engine = self.browser_config().unwrap_or_default().search_engine;
        let back = self.browser.place.back;
        let forward = self.browser.place.forward;
        let rows = items(&menu.under)
            .into_iter()
            .enumerate()
            .map(|(at, (label, item))| {
                if item == Item::Line {
                    return div()
                        .my_1()
                        .border_t_1()
                        .border_color(theme.border)
                        .into_any_element();
                }
                let words = match &item {
                    Item::Search(selection) => trf(
                        "Search {} for “{}”",
                        &[engine.title(), &shortened(selection)],
                    ),
                    _ => tr(label).to_owned(),
                };
                let off = (item == Item::Back && !back) || (item == Item::Forward && !forward);
                div()
                    .id(("browser-context", at))
                    .debug_selector(move || format!("browser-context-{label}"))
                    .px_2()
                    .rounded_md()
                    .child(words)
                    .map(|row| {
                        if off {
                            return row.text_color(theme.muted_foreground);
                        }
                        row.cursor_pointer()
                            .hover(|row| row.bg(theme.secondary))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.choose_page_item(item.clone(), window, cx);
                            }))
                    })
                    .into_any_element()
            });
        let card = div()
            .id("browser-context-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(220.))
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| _ = this.close_page_menu(cx)))
            .children(rows);
        Some(deferred(
            anchored()
                .position(menu.at)
                .snap_to_window_with_margin(px(8.))
                .child(card),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Item, Under, image_name, items};

    fn words(under: &Under) -> Vec<&'static str> {
        items(under).into_iter().map(|(label, _)| label).collect()
    }

    #[test]
    fn the_menu_is_about_what_was_pressed_on() {
        let page = Under {
            url: "http://h/".to_owned(),
            ..Under::default()
        };
        assert_eq!(
            words(&page),
            [
                "Back",
                "Forward",
                "Reload",
                "Open Page In Default Browser",
                "Copy Page URL",
                "",
                "Inspect"
            ]
        );
        let link = Under {
            link: "javascript:alert(1)".to_owned(),
            ..page.clone()
        };
        assert_eq!(words(&link)[..2], ["Copy Link Address", ""]);
        let field = Under {
            editable: true,
            ..page
        };
        assert!(
            items(&field)
                .iter()
                .any(|(_, item)| *item == Item::Edit("selectAll"))
        );
    }

    #[test]
    fn a_saved_picture_is_called_as_where_it_comes_from() {
        assert_eq!(image_name("http://h/a/dot.svg?x=1", b"<svg/>"), "dot.svg");
        assert_eq!(
            image_name("data:image/png;base64,x", b"\x89PNG"),
            "image.png"
        );
    }
}
