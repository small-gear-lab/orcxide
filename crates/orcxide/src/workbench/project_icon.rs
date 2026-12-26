// The icon of a project, the choices it is picked from and their words are ported from Orca
// (https://github.com/stablyai/orca), commit 2d3012bf3b93:
//   src/renderer/src/components/settings/repository/identity/RepositoryIconPicker.tsx
//   src/renderer/src/components/settings/repository/identity/RepositoryIconTabs.tsx
//   src/renderer/src/components/settings/repository/identity/use-repository-icon-image-picks.ts
//   src/renderer/src/components/repo/repo-icon.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The mark before the name of a project, and picking it in the settings of the project.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    MAX_PICTURE_BYTES, ProjectIcon, Repository, favicon_url, github_avatar_url, monogram,
};

use super::Workbench;
use super::dialog::button;
use super::sidebar::{badge, badge_of};
use crate::i18n::tr;

/// The symbols that are offered: the name each is kept by, and what it is called.
const SYMBOLS: [(&str, IconName, &str); 20] = [
    ("Folder", IconName::Folder, "Folder"),
    ("Code2", IconName::CodeXml, "Code"),
    ("SquareTerminal", IconName::SquareTerminal, "Terminal"),
    ("Bot", IconName::Bot, "Agent"),
    ("Package", IconName::Package, "Package"),
    ("Database", IconName::Database, "Database"),
    ("Globe", IconName::Globe, "Web"),
    ("Server", IconName::Server, "Server"),
    ("Cpu", IconName::Cpu, "Compute"),
    ("Layers", IconName::Layers, "Layers"),
    ("Braces", IconName::Braces, "API"),
    ("Rocket", IconName::Rocket, "Launch"),
    ("Wrench", IconName::Wrench, "Tools"),
    ("Briefcase", IconName::Briefcase, "Work"),
    ("Building2", IconName::Building2, "Company"),
    ("Palette", IconName::Palette, "Design"),
    ("Gauge", IconName::Gauge, "Metrics"),
    ("Sparkles", IconName::Sparkles, "AI"),
    ("Shapes", IconName::Shapes, "Shapes"),
    ("Box", IconName::Box, "Box"),
];

/// How many emoji a search shows.
const FOUND: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IconTab {
    Letters,
    Avatar,
    Symbol,
    Emoji,
}

const TABS: [(IconTab, &str, &str); 4] = [
    (IconTab::Letters, "icon-tab-letters", "Letters"),
    (IconTab::Avatar, "icon-tab-avatar", "Avatar"),
    (IconTab::Symbol, "icon-tab-symbol", "Icon"),
    (IconTab::Emoji, "icon-tab-emoji", "Emoji"),
];

/// The fields of the picker, in the form of the settings of one project.
pub(super) struct IconPicker {
    tab: IconTab,
    letters: Entity<InputState>,
    website: Entity<InputState>,
    search: Entity<InputState>,
    problem: Option<&'static str>,
    /// Counts the choices, so that a picture that arrives after a later one is dropped.
    asked: u32,
    _heard: [Subscription; 2],
}

impl IconPicker {
    pub(super) fn new(
        icon: Option<&ProjectIcon>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let tab = match icon {
            None | Some(ProjectIcon::Letters(_)) => IconTab::Letters,
            Some(ProjectIcon::Picture(_)) => IconTab::Avatar,
            Some(ProjectIcon::Symbol(_)) => IconTab::Symbol,
            Some(ProjectIcon::Emoji(_)) => IconTab::Emoji,
        };
        let text = match icon {
            Some(ProjectIcon::Letters(text)) => text.clone(),
            _ => String::new(),
        };
        let letters = cx.new(|cx| InputState::new(window, cx).default_value(text));
        let website = cx.new(|cx| InputState::new(window, cx).placeholder("example.com"));
        let search = cx.new(|cx| InputState::new(window, cx));
        let typed = cx.subscribe(&letters, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                let letters = monogram(&input.read(cx).value());
                this.pick_icon(letters.map(ProjectIcon::Letters), cx);
            }
        });
        let searched = cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            tab,
            letters,
            website,
            search,
            problem: None,
            asked: 0,
            _heard: [typed, searched],
        }
    }
}

/// The picture of an icon, decoded once.
fn decoded(data: &str) -> Option<Arc<Image>> {
    thread_local! {
        static DECODED: RefCell<HashMap<String, Arc<Image>>> = RefCell::default();
    }
    DECODED.with_borrow_mut(|known| {
        if let Some(image) = known.get(data) {
            return Some(image.clone());
        }
        let bytes = STANDARD.decode(data).ok()?;
        let image = Arc::new(Image::from_bytes(format_of(&bytes)?, bytes));
        known.insert(data.to_owned(), image.clone());
        Some(image)
    })
}

fn format_of(bytes: &[u8]) -> Option<ImageFormat> {
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    if starts(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if starts(&[0xff, 0xd8, 0xff]) {
        Some(ImageFormat::Jpeg)
    } else if starts(b"GIF8") {
        Some(ImageFormat::Gif)
    } else if starts(&[0, 0, 1, 0]) {
        Some(ImageFormat::Ico)
    } else if starts(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some(ImageFormat::Webp)
    } else {
        None
    }
}

/// The icon of a picture that is not too large and is of a kind that is shown.
fn picture(bytes: &[u8]) -> Option<ProjectIcon> {
    (bytes.len() <= MAX_PICTURE_BYTES && format_of(bytes).is_some())
        .then(|| ProjectIcon::Picture(STANDARD.encode(bytes)))
}

/// The picture at `url`, asked for with `curl`.
fn download(url: &str) -> Option<ProjectIcon> {
    let limit = MAX_PICTURE_BYTES.to_string();
    let output = Command::new("curl")
        .args(["--silent", "--fail", "--location", "--max-time", "10"])
        .args(["--proto", "=http,https", "--max-filesize", &limit])
        .args(["--user-agent", "orcxide", "--"])
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then_some(())?;
    picture(&output.stdout)
}

/// The picture of a chosen file, which has to be a PNG that is small enough.
fn uploaded(path: &Path) -> Result<ProjectIcon, &'static str> {
    let failed = "Failed to import repo icon";
    let data = std::fs::metadata(path).map_err(|_| failed)?;
    if !data.is_file() {
        return Err(failed);
    }
    if data.len() > MAX_PICTURE_BYTES as u64 {
        return Err("PNG uploads must be 256KB or smaller.");
    }
    let bytes = std::fs::read(path).map_err(|_| failed)?;
    if format_of(&bytes) != Some(ImageFormat::Png) {
        return Err(failed);
    }
    picture(&bytes).ok_or(failed)
}

fn colored(color: Option<&str>) -> Option<Rgba> {
    let digits = color?.strip_prefix('#')?;
    u32::from_str_radix(digits, 16).ok().map(rgb)
}

/// The mark of a project: its icon, or the first letter of its name, on or in its color.
pub(super) fn mark(
    number: usize,
    name: &str,
    icon: Option<&ProjectIcon>,
    color: Option<&str>,
) -> Div {
    let color = colored(color);
    let square = || {
        div()
            .size_4()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
    };
    let lettered = |base: Div| {
        base.when_some(color, |badge, color| {
            badge
                .bg(color)
                .text_color(white())
                .debug_selector(move || format!("project-color-mark-{number}"))
        })
    };
    let drawn = match icon {
        None => return lettered(badge(name)),
        Some(ProjectIcon::Letters(text)) => {
            return lettered(badge_of(name, text.clone()));
        }
        Some(ProjectIcon::Symbol(symbol)) => {
            let known = SYMBOLS.iter().find(|s| s.0 == symbol);
            let icon = Icon::new(known.map_or(IconName::Folder, |s| s.1)).size_4();
            square().child(icon.when_some(color, Styled::text_color))
        }
        Some(ProjectIcon::Emoji(emoji)) => square().text_xs().child(emoji.clone()),
        Some(ProjectIcon::Picture(data)) => match decoded(data) {
            Some(image) => square()
                .rounded_sm()
                .overflow_hidden()
                .child(img(image).size_full().object_fit(ObjectFit::Contain)),
            None => return lettered(badge(name)),
        },
    };
    drawn.debug_selector(move || format!("project-icon-mark-{number}"))
}

pub(super) fn project_badge(number: usize, repository: &Repository) -> Div {
    let settings = &repository.settings;
    mark(
        number,
        &repository.name,
        settings.icon.as_ref(),
        settings.color.as_deref(),
    )
}

impl Workbench {
    /// Choose the icon in the form; nothing is the first letter of the name, as before one was chosen.
    fn pick_icon(&mut self, icon: Option<ProjectIcon>, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.project_form {
            form.icon = icon;
            form.picker.problem = None;
            form.picker.asked += 1;
            cx.notify();
        }
    }

    fn icon_problem(&mut self, problem: &'static str, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.project_form {
            form.picker.problem = Some(problem);
            cx.notify();
        }
    }

    /// Find a picture aside, and take it unless something else was chosen or another project is edited by then.
    pub(super) fn fetch_icon(
        &mut self,
        find: impl FnOnce() -> Result<ProjectIcon, &'static str> + Send + 'static,
        cx: &Context<Self>,
    ) {
        let Some(form) = &mut self.project_form else {
            return;
        };
        form.picker.problem = None;
        form.picker.asked += 1;
        let wanted = (form.repository.clone(), form.picker.asked);
        let found = cx.background_spawn(async move { find() });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                let form = this.project_form.as_ref();
                let now = form.map(|f| (f.repository.clone(), f.picker.asked));
                if now != Some(wanted) {
                    return;
                }
                match found {
                    Ok(icon) => this.pick_icon(Some(icon), cx),
                    Err(problem) => this.icon_problem(problem, cx),
                }
            });
        })
        .detach();
    }

    fn use_github_avatar(&mut self, repository: PathBuf, cx: &Context<Self>) {
        self.fetch_icon(
            move || {
                let url = github_avatar_url(&repository)
                    .ok_or("No GitHub remote found for this repo.")?;
                download(&url).ok_or("Failed to import repo icon")
            },
            cx,
        );
    }

    fn use_favicon(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.project_form else {
            return;
        };
        let Some(url) = favicon_url(&form.picker.website.read(cx).value()) else {
            self.icon_problem("Enter a valid website URL.", cx);
            return;
        };
        self.fetch_icon(
            move || download(&url).ok_or("Failed to import repo icon"),
            cx,
        );
    }

    fn upload_icon(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Upload").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(path) = paths.into_iter().next() {
                    this.fetch_icon(move || uploaded(&path), cx);
                }
            });
        })
        .detach();
    }

    /// The part of the settings of a project where its icon is picked.
    pub(super) fn icon_choices(
        &self,
        name: &str,
        picker: &IconPicker,
        icon: Option<&ProjectIcon>,
        color: Option<&str>,
        cx: &Context<Self>,
    ) -> Div {
        let tabs = TABS.map(|(tab, id, said)| {
            button(id, tr(said), picker.tab == tab, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.project_form {
                        form.picker.tab = tab;
                        cx.notify();
                    }
                }))
        });
        let panel = match picker.tab {
            IconTab::Letters => div().w_24().child(Input::new(&picker.letters)),
            IconTab::Avatar => self.avatar_choices(picker, cx),
            IconTab::Symbol => Self::symbol_choices(icon, cx),
            IconTab::Emoji => Self::emoji_choices(picker, cx),
        };
        let reset = button("icon-reset", tr("Reset"), false, cx)
            .debug_selector(|| "icon-reset".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(form) = &this.project_form {
                    let letters = form.picker.letters.clone();
                    letters.update(cx, |input, cx| input.set_value("", window, cx));
                }
                this.pick_icon(None, cx);
            }));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(mark(usize::MAX, name, icon, color))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Project icon")),
                    )
                    .child(reset),
            )
            .child(div().flex().gap_1().children(tabs))
            .child(panel)
            .children(picker.problem.map(|problem| {
                div()
                    .debug_selector(|| "icon-problem".to_owned())
                    .text_color(cx.theme().danger)
                    .child(tr(problem))
            }))
    }

    fn avatar_choices(&self, picker: &IconPicker, cx: &Context<Self>) -> Div {
        let repository = self.project_form.as_ref().map(|f| f.repository.clone());
        let github = button("icon-github", tr("Use GitHub avatar"), false, cx)
            .debug_selector(|| "icon-github".to_owned())
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(repository) = repository.clone() {
                    this.use_github_avatar(repository, cx);
                }
            }));
        let upload = button("icon-upload", tr("Upload PNG"), false, cx)
            .debug_selector(|| "icon-upload".to_owned())
            .on_click(cx.listener(|_, _, window, cx| Self::upload_icon(window, cx)));
        let favicon = button("icon-favicon", tr("Favicon"), false, cx)
            .debug_selector(|| "icon-favicon".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.use_favicon(cx)));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().gap_2().child(github).child(upload))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&picker.website)))
                    .child(favicon),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("PNG uploads must be 256KB or smaller.")),
            )
    }

    fn symbol_choices(icon: Option<&ProjectIcon>, cx: &Context<Self>) -> Div {
        let chosen = match icon {
            Some(ProjectIcon::Symbol(name)) => Some(name.as_str()),
            _ => None,
        };
        let symbols = SYMBOLS.iter().enumerate().map(|(at, &(name, icon, said))| {
            div()
                .id(("icon-symbol", at))
                .debug_selector(move || format!("icon-symbol-{name}"))
                .size_7()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .when(chosen == Some(name), |this| this.bg(cx.theme().accent))
                .hover(|this| this.bg(cx.theme().accent))
                .tooltip(move |window, cx| Tooltip::new(tr(said)).build(window, cx))
                .child(Icon::new(icon).size_4())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_icon(Some(ProjectIcon::Symbol(name.to_owned())), cx);
                }))
        });
        div().flex().flex_wrap().gap_1().children(symbols)
    }

    fn emoji_choices(picker: &IconPicker, cx: &Context<Self>) -> Div {
        let query = picker.search.read(cx).value().to_string();
        let offered: Vec<&str> = if query.trim().is_empty() {
            crate::emoji::DEFAULTS.to_vec()
        } else {
            let found = crate::emoji::search(&query, FOUND);
            found.into_iter().map(|(emoji, _)| emoji).collect()
        };
        let emoji = offered.into_iter().enumerate().map(|(at, emoji)| {
            div()
                .id(("icon-emoji", at))
                .debug_selector(move || format!("icon-emoji-{at}"))
                .size_7()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|this| this.bg(cx.theme().accent))
                .child(emoji)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_icon(Some(ProjectIcon::Emoji(emoji.to_owned())), cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Input::new(&picker.search))
            .child(div().flex().flex_wrap().gap_1().children(emoji))
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::{MAX_PICTURE_BYTES, ProjectIcon};

    use super::{download, picture, uploaded};
    use crate::updates::serve;

    #[test]
    fn only_a_small_picture_of_a_known_kind_is_taken() {
        let png = b"\x89PNG\r\n\x1a\nrest";
        assert!(matches!(picture(png), Some(ProjectIcon::Picture(_))));
        assert_eq!(picture(b"<html>"), None);
        let mut large = png.to_vec();
        large.resize(MAX_PICTURE_BYTES + 1, 0);
        assert_eq!(picture(&large), None);

        let path = std::env::temp_dir().join(format!("orcxide-icon-{}", std::process::id()));
        std::fs::write(&path, &large).expect("write");
        assert_eq!(
            uploaded(&path),
            Err("PNG uploads must be 256KB or smaller.")
        );
        std::fs::write(&path, b"GIF89a").expect("write");
        assert_eq!(uploaded(&path), Err("Failed to import repo icon"));
        std::fs::write(&path, png).expect("write");
        assert!(uploaded(&path).is_ok());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_picture_of_the_web_is_taken_only_when_the_server_gives_one() {
        assert!(download(&serve("200 OK", "GIF89a")).is_some());
        assert_eq!(download(&serve("200 OK", "<html>")), None);
        assert_eq!(download(&serve("404 Not Found", "GIF89a")), None);
        assert_eq!(download("file:///etc/passwd"), None);
    }
}
