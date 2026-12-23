//! The settings that can be changed in the window, found by typing.

use crate::i18n::{Language, set_language, tr};
use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use toml_edit::{DocumentMut, Item, Table, value};

use super::{Overlay, Workbench};
use crate::config::{Config, ThemeChoice};

/// A setting with a few values; a press goes to the next one.
struct Setting {
    /// The table and the key, as in the file.
    key: &'static str,
    said: &'static str,
    shown: fn(&Config) -> String,
    next: fn(&Config) -> toml_edit::Value,
}

const SETTINGS: &[Setting] = &[
    Setting {
        key: "language",
        said: "The language of the window: en or ja",
        shown: |c| match c.language {
            Language::English => "en".to_owned(),
            Language::Japanese => "ja".to_owned(),
        },
        next: |c| match c.language {
            Language::English => "ja".into(),
            Language::Japanese => "en".into(),
        },
    },
    Setting {
        key: "theme",
        said: "Colors: dark, light, or as the desktop says",
        shown: |c| format!("{:?}", c.theme).to_lowercase(),
        next: |c| {
            match c.theme {
                ThemeChoice::Dark => "light",
                ThemeChoice::Light => "system",
                ThemeChoice::System => "dark",
            }
            .into()
        },
    },
    Setting {
        key: "autosave",
        said: "Save an edited file when the typing stops",
        shown: |c| c.autosave.to_string(),
        next: |c| (!c.autosave).into(),
    },
    Setting {
        key: "notifications.enabled",
        said: "Say on the desktop that an agent asks or is done",
        shown: |c| c.notifications.enabled.to_string(),
        next: |c| (!c.notifications.enabled).into(),
    },
    Setting {
        key: "notifications.keep_awake",
        said: "Do not sleep while an agent works",
        shown: |c| c.notifications.keep_awake.to_string(),
        next: |c| (!c.notifications.keep_awake).into(),
    },
];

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

    /// Give the setting its next value, in the file and in the window.
    pub(super) fn change_setting(
        &mut self,
        key: &str,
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
            .and_then(|config| write(&files.user, setting.key, (setting.next)(&config)))
            .and_then(|()| load());
        match changed {
            Ok(config) => {
                set_language(config.language);
                set_theme(config.theme, Some(window), cx);
                self.set_autosave(config.autosave);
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

    pub(super) fn settings_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(files) = &self.settings.files else {
            return div().into_any_element();
        };
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        let sought = self
            .settings
            .search
            .as_ref()
            .map_or_else(String::new, |(input, _)| {
                input.read(cx).value().to_lowercase()
            });
        let rows = SETTINGS
            .iter()
            .enumerate()
            .filter(|(_, s)| s.key.contains(&sought) || tr(s.said).to_lowercase().contains(&sought))
            .map(|(index, setting)| {
                let fixed = managed(&files.managed, setting.key);
                let key = setting.key;
                div()
                    .id(("setting", index))
                    .debug_selector(move || format!("setting-{key}"))
                    .flex()
                    .gap_3()
                    .child(div().w(px(220.)).child(key))
                    .child(div().w(px(80.)).child((setting.shown)(&config)))
                    .child(div().flex_1().opacity(0.6).child(tr(setting.said)))
                    .children(fixed.then_some(tr("set by the administrator")))
                    .when(!fixed, |row| {
                        row.cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.change_setting(key, window, cx);
                            }))
                    })
            });
        div()
            .id("settings")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_2()
            .gap_1()
            .text_sm()
            .children(
                self.settings
                    .search
                    .as_ref()
                    .map(|(input, _)| Input::new(input)),
            )
            .children(self.settings.said.clone())
            .children(rows)
            .child(
                div()
                    .id("settings-file")
                    .cursor_pointer()
                    .child(tr(
                        "Everything else: edit the file (read at the next start)",
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.edit_settings(window, cx))),
            )
            .into_any_element()
    }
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
