//! The settings that can be changed in the window, found by typing.

use crate::i18n::{Language, set_language, tr};
use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use toml_edit::{DocumentMut, Item, Table, value};

use super::{Overlay, Workbench};
use crate::config::{Config, ThemeChoice};

/// How a setting is shown and changed.
enum Control {
    /// On or off.
    Switch(fn(&Config) -> bool),
    /// One of a few values, and which of them is chosen.
    Choice(&'static [&'static str], fn(&Config) -> &'static str),
}

struct Setting {
    /// The table and the key, as in the file.
    key: &'static str,
    section: Section,
    title: &'static str,
    said: &'static str,
    control: Control,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    General,
    Appearance,
    Notifications,
}

impl Section {
    const ALL: [Self; 3] = [Self::General, Self::Appearance, Self::Notifications];

    const fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Notifications => "Notifications",
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::General => IconName::House,
            Self::Appearance => IconName::Palette,
            Self::Notifications => IconName::Bell,
        }
    }
}

const SETTINGS: &[Setting] = &[
    Setting {
        key: "language",
        section: Section::General,
        title: "Language",
        said: "The language of the window: en or ja",
        control: Control::Choice(&["en", "ja"], |c| match c.language {
            Language::English => "en",
            Language::Japanese => "ja",
        }),
    },
    Setting {
        key: "autosave",
        section: Section::General,
        title: "Autosave",
        said: "Save an edited file when the typing stops",
        control: Control::Switch(|c| c.autosave),
    },
    Setting {
        key: "vim",
        section: Section::General,
        title: "Vim keys",
        said: "Normal and insert mode in the built-in editor",
        control: Control::Switch(|c| c.vim),
    },
    Setting {
        key: "theme",
        section: Section::Appearance,
        title: "Theme",
        said: "Colors: dark, light, or as the desktop says",
        control: Control::Choice(&["system", "dark", "light"], |c| match c.theme {
            ThemeChoice::System => "system",
            ThemeChoice::Dark => "dark",
            ThemeChoice::Light => "light",
        }),
    },
    Setting {
        key: "notifications.enabled",
        section: Section::Notifications,
        title: "Desktop notifications",
        said: "Say on the desktop that an agent asks or is done",
        control: Control::Switch(|c| c.notifications.enabled),
    },
    Setting {
        key: "notifications.keep_awake",
        section: Section::Notifications,
        title: "Keep awake",
        said: "Do not sleep while an agent works",
        control: Control::Switch(|c| c.notifications.keep_awake),
    },
];

impl Setting {
    /// The value a press on the row gives: the other one, or the one after.
    fn next(&self, config: &Config) -> toml_edit::Value {
        match self.control {
            Control::Switch(on) => (!on(config)).into(),
            Control::Choice(values, chosen) => {
                let at = values.iter().position(|v| *v == chosen(config));
                values[at.map_or(0, |at| (at + 1) % values.len())].into()
            }
        }
    }

    fn matches(&self, sought: &str) -> bool {
        self.key.contains(sought)
            || tr(self.title).to_lowercase().contains(sought)
            || tr(self.said).to_lowercase().contains(sought)
    }
}

/// The files of the settings: that of the user, and that of an administrator.
#[derive(Debug, Clone)]
pub struct SettingsFiles {
    pub user: PathBuf,
    pub managed: PathBuf,
}

#[derive(Default)]
pub(super) struct Settings {
    pub(super) files: Option<SettingsFiles>,
    search: Option<(Entity<InputState>, Subscription)>,
    said: Option<SharedString>,
    section: Section,
}

/// Whether the file of an administrator fixes `key`.
fn managed(file: &Path, key: &str) -> bool {
    let Ok(table) = fs::read_to_string(file)
        .unwrap_or_default()
        .parse::<toml::Table>()
    else {
        return false;
    };
    let mut parts = key.split('.');
    let first = parts.next().and_then(|part| table.get(part));
    parts
        .try_fold(first, |found, part| found.map(|v| v.get(part)))
        .flatten()
        .is_some()
}

/// Set `key` in the file, and leave the rest of it, comments too, as it was.
fn write(file: &Path, key: &str, new: toml_edit::Value) -> Result<(), String> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.to_string()),
    };
    let mut document: DocumentMut = text.parse().map_err(|error| format!("{error}"))?;
    let (table, key) = match key.split_once('.') {
        Some((table, key)) => {
            let found = document
                .entry(table)
                .or_insert_with(|| Item::Table(Table::new()));
            let found = found
                .as_table_like_mut()
                .ok_or_else(|| format!("{table} is not a table"))?;
            (found, key)
        }
        None => (
            document.as_table_mut() as &mut dyn toml_edit::TableLike,
            key,
        ),
    };
    // In its place, so that the comments around it stay.
    if let Some(Item::Value(old)) = table.get_mut(key) {
        let decor = old.decor().clone();
        *old = new;
        *old.decor_mut() = decor;
    } else {
        table.insert(key, value(new));
    }
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    fs::write(file, document.to_string()).map_err(|error| error.to_string())
}

/// Give the window the colors of the choice.
pub fn set_theme(choice: ThemeChoice, window: Option<&mut Window>, cx: &mut App) {
    match choice {
        ThemeChoice::Dark => Theme::change(ThemeMode::Dark, window, cx),
        ThemeChoice::Light => Theme::change(ThemeMode::Light, window, cx),
        ThemeChoice::System => Theme::sync_system_appearance(window, cx),
    }
}

impl Workbench {
    pub fn set_settings_files(&mut self, files: Option<SettingsFiles>) {
        self.settings.files = files;
    }

    pub(super) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Settings);
        self.cleanup = None;
        self.settings.said = None;
        if self.overlay == Some(Overlay::Settings) {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find a setting")));
            let typed = cx.subscribe(&input, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.settings.search = Some((input, typed));
        } else {
            self.settings.search = None;
        }
        self.focus_active(window, cx);
    }

    pub(super) fn focus_settings(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.settings.search {
            Some((input, _)) => input.update(cx, |input, cx| input.focus(window, cx)),
            None => self.overlay_focus.focus(window, cx),
        }
    }

    /// Give the setting `wanted`, or its next value, in the file and in the window.
    pub(super) fn change_setting(
        &mut self,
        key: &str,
        wanted: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(files), Some(setting)) = (
            self.settings.files.clone(),
            SETTINGS.iter().find(|s| s.key == key),
        ) else {
            return;
        };
        let load = || Config::load_from(Some(&files.user), &files.managed);
        let changed = load()
            .and_then(|config| {
                let new = wanted.map_or_else(|| setting.next(&config), Into::into);
                write(&files.user, setting.key, new)
            })
            .and_then(|()| load());
        match changed {
            Ok(config) => {
                set_language(config.language);
                set_theme(config.theme, Some(window), cx);
                self.set_autosave(config.autosave);
                self.set_vim(config.vim, window, cx);
                self.set_notifications(config.notifications);
                self.settings.said = None;
            }
            Err(error) => self.settings.said = Some(error.into()),
        }
        // The press took the focus from the search.
        self.focus_settings(window, cx);
        cx.notify();
    }

    fn edit_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = self.settings.files.clone() else {
            return;
        };
        if !files.user.exists()
            && let Some(directory) = files.user.parent()
        {
            // Opening a file that is not there shows an error instead of an editor.
            let _ = fs::create_dir_all(directory).and_then(|()| fs::write(&files.user, ""));
        }
        self.view_file(&files.user, window, cx);
    }

    fn sought(&self, cx: &Context<Self>) -> String {
        self.settings
            .search
            .as_ref()
            .map_or_else(String::new, |(input, _)| {
                input.read(cx).value().to_lowercase()
            })
    }

    /// What stands in the place of the sidebar: the way back, the search and the sections.
    pub(super) fn settings_nav(&self, cx: &Context<Self>) -> Div {
        let searching = !self.sought(cx).is_empty();
        let row = |id: &'static str, icon: IconName, name: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .h_8()
                .px_3()
                .rounded_lg()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().sidebar_accent))
                .child(Icon::new(icon).size_4())
                .child(tr(name))
        };
        let sections = Section::ALL.into_iter().map(|section| {
            row(section.name(), section.icon(), section.name())
                .when(!searching && self.settings.section == section, |row| {
                    row.bg(cx.theme().sidebar_accent)
                        .font_weight(FontWeight::MEDIUM)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settings.section = section;
                    this.focus_settings(window, cx);
                    cx.notify();
                }))
        });
        div()
            .w(px(256.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .text_sm()
            .child(
                row("back-to-app", IconName::ArrowLeft, "Back to app")
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx))),
            )
            .children(
                self.settings
                    .search
                    .as_ref()
                    .map(|(input, _)| Input::new(input)),
            )
            .children(sections)
    }

    fn setting_row(
        setting: &'static Setting,
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let key = setting.key;
        let control = match setting.control {
            Control::Switch(on) => switch(on(config), cx),
            Control::Choice(values, chosen) => {
                let chosen = chosen(config);
                let segments = values.iter().map(|&value| {
                    div()
                        .id(value)
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .when(value == chosen, |segment| {
                            segment
                                .bg(cx.theme().secondary)
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .when(!fixed, |segment| {
                            segment.cursor_pointer().on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.change_setting(key, Some(value), window, cx);
                                },
                            ))
                        })
                        .child(value)
                });
                div()
                    .flex()
                    .gap_0p5()
                    .p_0p5()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .children(segments)
            }
        };
        let muted = cx.theme().muted_foreground;
        div()
            .id(key)
            .debug_selector(move || format!("setting-{key}"))
            .flex()
            .items_center()
            .gap_4()
            .px_4()
            .py_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr(setting.title)),
                    )
                    .child(div().text_color(muted).child(tr(setting.said)))
                    .children(fixed.then(|| {
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("set by the administrator"))
                    })),
            )
            .child(control)
            .when(!fixed, |row| {
                row.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.change_setting(key, None, window, cx);
                    }))
            })
    }

    pub(super) fn settings_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(files) = &self.settings.files else {
            return div().into_any_element();
        };
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        let sought = self.sought(cx);
        // A search looks in every section.
        let cards = Section::ALL.into_iter().filter_map(|section| {
            if sought.is_empty() && section != self.settings.section {
                return None;
            }
            let rows: Vec<_> = SETTINGS
                .iter()
                .filter(|s| s.section == section && s.matches(&sought))
                .map(|setting| {
                    let fixed = managed(&files.managed, setting.key);
                    Self::setting_row(setting, &config, fixed, cx)
                })
                .enumerate()
                .map(|(at, row)| {
                    row.when(at > 0, |row| {
                        row.border_t_1().border_color(cx.theme().border)
                    })
                })
                .collect();
            (!rows.is_empty()).then(|| {
                let card = div()
                    .flex()
                    .flex_col()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .children(rows);
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr(section.name())),
                    )
                    .child(card)
            })
        });
        div()
            .id("settings")
            .track_focus(&self.overlay_focus)
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .p_6()
            .text_sm()
            .child(
                div()
                    .w_full()
                    .max_w(px(720.))
                    .flex()
                    .flex_col()
                    .gap_6()
                    .children(self.settings.said.clone())
                    .children(cards)
                    .child(
                        div()
                            .id("settings-file")
                            .cursor_pointer()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr(
                                "Everything else: edit the file (read at the next start)",
                            ))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.edit_settings(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }
}

/// The picture of a switch; the row it is in takes the press.
fn switch(on: bool, cx: &App) -> Div {
    div()
        .w(px(32.))
        .h(px(18.))
        .flex_none()
        .flex()
        .items_center()
        .px(px(2.))
        .rounded_full()
        .bg(if on {
            cx.theme().primary
        } else {
            cx.theme().input
        })
        .when(on, Styled::justify_end)
        .child(div().size(px(14.)).rounded_full().bg(cx.theme().background))
}

#[cfg(test)]
mod tests {
    use super::{managed, write};

    #[test]
    fn a_value_is_set_and_the_rest_is_kept() {
        let root = std::env::temp_dir().join(format!("orcxide-settings-{}", std::process::id()));
        let file = root.join("new/config.toml");
        write(&file, "autosave", true.into()).expect("a new file");
        std::fs::write(&file, "# mine\nautosave = false\n[font]\nsize = 12\n").expect("write");
        write(&file, "autosave", true.into()).expect("set");
        write(&file, "notifications.enabled", false.into()).expect("a new table");
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(
            text.starts_with("# mine\nautosave = true\n[font]\nsize = 12\n"),
            "{text}"
        );
        assert!(text.contains("[notifications]\nenabled = false"), "{text}");
        assert!(managed(&file, "notifications.enabled") && managed(&file, "autosave"));
        assert!(!managed(&file, "notifications.sound") && !managed(&file, "theme"));
        std::fs::write(&file, "nonsense").expect("write");
        assert!(write(&file, "autosave", true.into()).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
