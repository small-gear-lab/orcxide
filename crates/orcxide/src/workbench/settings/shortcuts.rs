// The list of the shortcuts, its filters and how a key is recorded, added, removed, reset and disabled follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c, and so do the texts:
//   src/renderer/src/components/settings/shortcuts/ShortcutsPane.tsx
//   src/renderer/src/components/settings/shortcuts/ShortcutRowsList.tsx
//   src/renderer/src/components/settings/shortcuts/ShortcutCommandBlock.tsx
//   src/renderer/src/components/settings/shortcuts/ShortcutBindingSubRow.tsx
//   src/renderer/src/components/settings/shortcuts/ShortcutRecorderButton.tsx
//   src/renderer/src/components/settings/shortcuts/ShortcutFilterRail.tsx
//   src/renderer/src/components/settings/shortcuts/use-keybinding-action-editor.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The shortcuts in the settings: listed, and changed by pressing the new keys.

use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{SettingsFiles, managed};
use crate::config::{Config, ShortcutPriority};
use crate::i18n::{tr, trf};
use crate::workbench::double_tap::modifier_alone;
use crate::workbench::shortcuts::{
    self, AGENT_TAB, DIGITS, Keys, Refused, SHORTCUTS, Shortcut, caps, formatted,
};
use crate::workbench::sidebar::small;
use crate::workbench::{Overlay, Workbench};
use orcxide_core::AGENTS;

/// The keys of a binding, each in a cap of its own.
fn key_caps(name: &str, key: &str, cx: &App) -> Div {
    div()
        .flex()
        .gap_1()
        .children(caps(name, key).into_iter().map(|cap| {
            div()
                .min_w_5()
                .px_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().muted)
                .text_xs()
                .text_center()
                .child(cap)
        }))
}

/// A word of a row, in a frame.
fn badge(text: &'static str, cx: &App) -> Div {
    div()
        .px_1()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(tr(text))
}

/// What is said about an action and the keys of a terminal, with what it means on hover.
fn terminal_badge(name: &str, status: (&'static str, &'static str), cx: &App) -> Stateful<Div> {
    let (word, meaning) = status;
    div()
        .id(SharedString::from(format!("terminal-{name}")))
        .tooltip(move |window, cx| Tooltip::new(tr(meaning)).build(window, cx))
        .child(badge(word, cx))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Modified,
    Unassigned,
    Conflicts,
}

impl Filter {
    const ALL: [Self; 4] = [Self::All, Self::Modified, Self::Unassigned, Self::Conflicts];

    const fn name(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Modified => "Modified",
            Self::Unassigned => "Unassigned",
            Self::Conflicts => "Conflicts",
        }
    }

    fn takes(self, name: &str, chosen: &BTreeMap<String, Keys>) -> bool {
        match self {
            Self::All => true,
            Self::Modified => chosen.contains_key(name),
            Self::Unassigned => shortcuts::keys_of(name, chosen).is_empty(),
            Self::Conflicts => shortcuts::yielded_to(name, chosen).is_some(),
        }
    }
}

/// An action whose next key press is its new key.
struct Recording {
    name: &'static str,
    /// Which of its keys is replaced; past the last, one is added.
    at: usize,
    _keys: Subscription,
}

#[derive(Default)]
pub(in crate::workbench) struct Editing {
    recording: Option<Recording>,
    /// What was wrong with the last change of an action.
    error: Option<(&'static str, String)>,
    /// The keys of the actions that were disabled, for enabling them again.
    remembered: BTreeMap<&'static str, Vec<String>>,
    filter: Filter,
}

impl Editing {
    /// Stop listening, as when the settings are left.
    pub(super) fn stop(&mut self) {
        self.recording = None;
        self.error = None;
    }
}

/// What a shortcut is called in the language of the window. That of an agent names the agent.
fn title_of(shortcut: &Shortcut) -> String {
    let agent = shortcut.name.strip_prefix(AGENT_TAB);
    let agent = agent.and_then(|id| AGENTS.iter().find(|agent| agent.id == id));
    agent.map_or_else(
        || tr(shortcut.title).to_owned(),
        |agent| trf("New {} tab", &[agent.name]),
    )
}

/// The name of an action in the language of the window.
fn title(name: &str) -> String {
    let found = SHORTCUTS.iter().find(|shortcut| shortcut.name == name);
    found.map_or_default(title_of)
}

/// What the file is to say for an action that is given `stroke` in place of its key `at`, or why not. Nothing is
/// what it says for an action with its usual keys.
fn recorded(
    chosen: &BTreeMap<String, Keys>,
    name: &str,
    at: usize,
    stroke: &str,
) -> Result<Option<Keys>, String> {
    shortcuts::check_key(name, stroke).map_err(|refused| {
        match refused {
            Refused::NotAKey => tr("Unable to parse shortcut."),
            Refused::NeedsModifier => tr("Include at least one modifier key."),
            Refused::NeedsDigit => tr("Pick a number key 1–9 with a modifier."),
        }
        .to_owned()
    })?;
    // A row of digits is named after its first.
    let stroke = if DIGITS.contains(&name) {
        format!("{}1", &stroke[..stroke.len() - 1])
    } else {
        stroke.to_owned()
    };
    if let Some(other) = shortcuts::taken_by(name, &stroke, chosen) {
        return Err(trf(
            "{} conflicts with {}.",
            &[&formatted(name, &stroke), &title(other)],
        ));
    }
    let mut keys: Vec<String> = shortcuts::keys_of(name, chosen)
        .into_iter()
        .map(str::to_owned)
        .collect();
    match keys.get_mut(at) {
        Some(key) => *key = stroke,
        None => keys.push(stroke),
    }
    let mut seen = Vec::new();
    keys.retain(|key| {
        let new = !seen.contains(key);
        seen.push(key.clone());
        new
    });
    Ok((keys != shortcuts::usual(name)).then_some(Keys(keys)))
}

/// The value of the file for `keys`.
fn written(Keys(mut keys): Keys) -> toml_edit::Value {
    match keys.len() {
        0 => "".into(),
        1 => keys.remove(0).into(),
        _ => keys.into_iter().collect::<toml_edit::Array>().into(),
    }
}

impl Workbench {
    /// Whether a shortcut is being recorded.
    #[cfg(test)]
    pub(in crate::workbench) const fn is_recording(&self) -> bool {
        self.settings.shortcuts.recording.is_some()
    }

    #[cfg(test)]
    pub(in crate::workbench) fn shortcut_error(&self) -> Option<&str> {
        let error = self.settings.shortcuts.error.as_ref();
        error.map(|(_, text)| text.as_str())
    }

    pub(in crate::workbench) fn chosen_keys(&self) -> BTreeMap<String, Keys> {
        let files = self.settings.files.as_ref();
        files
            .and_then(|files| Config::load_from(Some(&files.user), &files.managed).ok())
            .unwrap_or_default()
            .keybindings
    }

    /// Take the next key press for the action.
    fn record_shortcut(&mut self, name: &'static str, at: usize, cx: &mut Context<Self>) {
        let workbench = cx.weak_entity();
        // Before the shortcuts act, so that the key that is pressed does nothing else.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let stroke = event.keystroke.clone();
            let taken = workbench.update(cx, |this, cx| this.take_stroke(&stroke, window, cx));
            if taken.unwrap_or_default() {
                cx.stop_propagation();
            }
        });
        self.settings.shortcuts.recording = Some(Recording {
            name,
            at,
            _keys: keys,
        });
        self.settings.shortcuts.error = None;
        cx.notify();
    }

    /// Whether the key was for the recording.
    fn take_stroke(
        &mut self,
        stroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // A modifier by itself is not a shortcut, but may be the first of a double tap.
        if self.recording_for(cx).is_none() || modifier_alone(stroke) {
            return false;
        }
        if stroke.key == "escape" && !stroke.modifiers.modified() {
            self.settings.shortcuts.stop();
            cx.notify();
            return true;
        }
        self.take_recorded(&stroke.unparse(OperatingSystem::Linux), window, cx);
        true
    }

    /// The action and its key that the next press is for, while the settings show.
    fn recording_for(&mut self, cx: &mut Context<Self>) -> Option<(&'static str, usize)> {
        let Recording { name, at, .. } = *self.settings.shortcuts.recording.as_ref()?;
        // The settings were left with the mouse.
        if self.overlay != Some(Overlay::Settings) {
            self.settings.shortcuts.stop();
            cx.notify();
            return None;
        }
        Some((name, at))
    }

    /// Give the action that is recorded `key`, or say why not.
    pub(in crate::workbench) fn take_recorded(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((name, at)) = self.recording_for(cx) else {
            return false;
        };
        match recorded(&self.chosen_keys(), name, at, key) {
            Ok(keys) => {
                self.settings.shortcuts.recording = None;
                self.settings.shortcuts.error = None;
                self.put_shortcut(name, keys, window, cx);
            }
            // It goes on listening.
            Err(error) => {
                self.settings.shortcuts.error = Some((name, error));
                cx.notify();
            }
        }
        true
    }

    /// Give the action `keys` in the file, or its usual ones with none, unless the file would not be read.
    fn put_shortcut(
        &mut self,
        name: &'static str,
        keys: Option<Keys>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut chosen = self.chosen_keys();
        match &keys {
            Some(keys) => chosen.insert(name.to_owned(), keys.clone()),
            None => chosen.remove(name),
        };
        if let Err(error) = shortcuts::check_keys(&chosen) {
            self.settings.shortcuts.error = Some((name, error));
            cx.notify();
            return;
        }
        let key = format!("keybindings.{name}");
        self.put_setting(&key, keys.map(written), window, cx);
    }

    fn change_keys(
        &mut self,
        name: &'static str,
        keys: Option<Keys>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.shortcuts.stop();
        self.put_shortcut(name, keys, window, cx);
    }

    fn disable_shortcut(
        &mut self,
        name: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keys: Vec<String> = shortcuts::keys_of(name, &self.chosen_keys())
            .into_iter()
            .map(str::to_owned)
            .collect();
        self.settings.shortcuts.remembered.insert(name, keys);
        self.change_keys(name, Some(Keys(Vec::new())), window, cx);
    }

    /// The keys of one binding, to be pressed for recording another in its place.
    fn recorder(
        &self,
        shortcut: &'static Shortcut,
        at: usize,
        key: Option<&str>,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let name = shortcut.name;
        let listening = self
            .settings
            .shortcuts
            .recording
            .as_ref()
            .is_some_and(|recording| recording.name == name && recording.at == at);
        let shown = key.filter(|_| !listening).map_or_else(
            || {
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Press keys…"))
            },
            |key| key_caps(name, key, cx),
        );
        let tip = if listening {
            "Listening for shortcut"
        } else {
            "Change shortcut"
        };
        div()
            .id(SharedString::from(format!("record-{name}-{at}")))
            .debug_selector(move || format!("record-{name}-{at}"))
            .min_h_6()
            .px_2()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .rounded_md()
            .border_1()
            .border_color(if listening {
                cx.theme().ring
            } else {
                transparent_black()
            })
            .child(shown)
            .when(!fixed, |recorder| {
                recorder
                    .cursor_pointer()
                    .hover(|recorder| recorder.bg(cx.theme().accent))
                    .tooltip(move |window, cx| Tooltip::new(tr(tip)).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.record_shortcut(name, at, cx);
                    }))
            })
    }

    /// A small button of a row, named by `tip`.
    fn row_button(
        id: String,
        icon: IconName,
        tip: &'static str,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        small(SharedString::from(id.clone()), icon)
            .debug_selector(move || id)
            .text_color(cx.theme().muted_foreground)
            .tooltip(move |window, cx| Tooltip::new(tr(tip)).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))
    }

    /// What adds to the keys of an action, resets them and disables them.
    fn shortcut_buttons(
        &self,
        name: &'static str,
        keys: &[&str],
        modified: bool,
        listening: Option<usize>,
        cx: &Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let muted = cx.theme().muted_foreground;
        let editing = &self.settings.shortcuts;
        let mut buttons = Vec::new();
        if !keys.is_empty() && listening.is_none_or(|at| at < keys.len()) {
            let next = keys.len();
            buttons.push(Self::row_button(
                format!("add-{name}"),
                IconName::Plus,
                "Add another shortcut",
                move |this, _, cx| this.record_shortcut(name, next, cx),
                cx,
            ));
        }
        if modified {
            buttons.push(Self::row_button(
                format!("reset-{name}"),
                IconName::RotateCcw,
                "Reset to default",
                move |this, window, cx| this.change_keys(name, None, window, cx),
                cx,
            ));
        }
        if !keys.is_empty() {
            buttons.push(Self::row_button(
                format!("disable-{name}"),
                IconName::Ban,
                "Disable shortcut",
                move |this, window, cx| this.disable_shortcut(name, window, cx),
                cx,
            ));
        } else if listening.is_none() {
            match editing.remembered.get(name).filter(|keys| !keys.is_empty()) {
                Some(remembered) if modified => {
                    let remembered = remembered.clone();
                    let enable = div()
                        .id(SharedString::from(format!("enable-{name}")))
                        .px_1()
                        .cursor_pointer()
                        .text_color(muted)
                        .child(tr("Enable"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let keys = Keys(remembered.clone());
                            let keys = (keys.0 != shortcuts::usual(name)).then_some(keys);
                            this.change_keys(name, keys, window, cx);
                        }));
                    buttons.push(enable);
                }
                _ => buttons.push(Self::row_button(
                    format!("add-{name}"),
                    IconName::Plus,
                    "Add shortcut",
                    move |this, _, cx| this.record_shortcut(name, 0, cx),
                    cx,
                )),
            }
        }
        buttons
    }

    /// The line of a key that is not the first, which can be removed by itself.
    fn other_binding(
        &self,
        shortcut: &'static Shortcut,
        at: usize,
        keys: &[&str],
        fixed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let name = shortcut.name;
        let remove = (!fixed).then(|| {
            let kept: Vec<String> = keys.iter().map(|&key| key.to_owned()).collect();
            Self::row_button(
                format!("remove-{name}-{at}"),
                IconName::X,
                "Remove this binding",
                move |this, window, cx| {
                    let mut kept = kept.clone();
                    kept.remove(at);
                    let keys = (kept != shortcuts::usual(name)).then_some(Keys(kept));
                    this.change_keys(name, keys, window, cx);
                },
                cx,
            )
        });
        div()
            .flex()
            .justify_end()
            .items_center()
            .gap_2()
            .children(remove)
            .child(self.recorder(shortcut, at, Some(keys[at]), fixed, cx))
    }

    fn shortcut_row(
        &self,
        shortcut: &'static Shortcut,
        chosen: &BTreeMap<String, Keys>,
        fixed: bool,
        terminal_first: bool,
        cx: &Context<Self>,
    ) -> Div {
        let name = shortcut.name;
        let editing = &self.settings.shortcuts;
        let muted = cx.theme().muted_foreground;
        let keys = shortcuts::keys_of(name, chosen);
        let modified = chosen.contains_key(name);
        let disabled = modified && keys.is_empty();
        let listening = editing
            .recording
            .as_ref()
            .filter(|recording| recording.name == name)
            .map(|recording| recording.at);
        let buttons = if fixed {
            Vec::new()
        } else {
            self.shortcut_buttons(name, &keys, modified, listening, cx)
        };
        let first = keys
            .first()
            .map(|key| self.recorder(shortcut, 0, Some(key), fixed, cx));
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .when(disabled, |title| title.text_color(muted))
                            .child(title_of(shortcut)),
                    )
                    .children(modified.then(|| badge("Modified", cx)))
                    .children(disabled.then(|| badge("Disabled", cx)))
                    .children(
                        shortcuts::terminal_status(name, terminal_first)
                            .filter(|_| !keys.is_empty())
                            .map(|status| terminal_badge(name, status, cx)),
                    ),
            )
            .children(buttons)
            .children(first);
        let others = (1..keys.len()).map(|at| self.other_binding(shortcut, at, &keys, fixed, cx));
        // A key that is added has a line of its own, unless it is the first.
        let added = listening.filter(|&at| at >= keys.len()).map(|at| {
            div()
                .flex()
                .justify_end()
                .child(self.recorder(shortcut, at, None, fixed, cx))
        });
        let error = editing
            .error
            .as_ref()
            .filter(|(of, _)| *of == name)
            .map(|(_, error)| error.clone());
        let hint = listening.map(|_| {
            tr(if error.is_some() {
                "Press another shortcut, or Esc to cancel."
            } else {
                "Press a shortcut. Esc cancels."
            })
        });
        let warning = shortcuts::yielded_to(name, chosen)
            .filter(|_| error.is_none() && listening.is_none())
            .map(|(key, other)| {
                trf(
                    "{} conflicts with {}.",
                    &[&formatted(name, key), &title(other)],
                )
            });
        let wrong = error.or(warning);
        div()
            .debug_selector(move || format!("shortcut-{name}"))
            .flex()
            .flex_col()
            .gap_1()
            .px_4()
            .py_2()
            .child(head)
            .children(others)
            .children(added)
            .children(wrong.map(|wrong| div().text_xs().text_color(cx.theme().danger).child(wrong)))
            .children(hint.map(|hint| div().text_xs().text_color(muted).child(hint)))
            .children(fixed.then(|| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("set by the administrator"))
            }))
    }

    /// The filters, each with how many of the actions that were found it takes.
    fn filter_tabs(
        &self,
        found: &[&'static Shortcut],
        chosen: &BTreeMap<String, Keys>,
        cx: &Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let filter = self.settings.shortcuts.filter;
        Filter::ALL
            .into_iter()
            .map(move |tab| {
                let count = found.iter().filter(|s| tab.takes(s.name, chosen)).count();
                div()
                    .id(tab.name())
                    .debug_selector(move || format!("shortcuts-{}", tab.name()))
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .cursor_pointer()
                    .when(tab == filter, |tab| {
                        tab.bg(cx.theme().secondary).font_weight(FontWeight::MEDIUM)
                    })
                    .child(format!("{} {count}", tr(tab.name())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.shortcuts.filter = tab;
                        cx.notify();
                    }))
            })
            .collect()
    }

    /// The part of the settings with the shortcuts: of them, those that match what is sought.
    pub(super) fn shortcut_list(
        &self,
        files: &SettingsFiles,
        config: &Config,
        sought: &str,
        priority: Option<Stateful<Div>>,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let chosen = &config.keybindings;
        let filter = self.settings.shortcuts.filter;
        let found: Vec<&'static Shortcut> = SHORTCUTS
            .iter()
            // Without a board there is no key for it, as in Orca.
            .filter(|shortcut| config.board.available || shortcut.name != "ToggleBoard")
            .filter(|shortcut| {
                let keys = shortcuts::keys_of(shortcut.name, chosen);
                sought.is_empty()
                    || title_of(shortcut).to_lowercase().contains(sought)
                    || shortcut.name.to_lowercase().contains(sought)
                    || keys.iter().any(|key| {
                        formatted(shortcut.name, key)
                            .to_lowercase()
                            .contains(sought)
                    })
            })
            .collect();
        if found.is_empty() && priority.is_none() && !sought.is_empty() {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let tabs = self.filter_tabs(&found, chosen, cx);
        let mut groups: Vec<(&'static str, Vec<Div>)> = Vec::new();
        for shortcut in found
            .iter()
            .filter(|shortcut| filter.takes(shortcut.name, chosen))
        {
            let fixed = managed(&files.managed, &format!("keybindings.{}", shortcut.name));
            let first = config.shortcut_priority == ShortcutPriority::TerminalFirst;
            let row = self.shortcut_row(shortcut, chosen, fixed, first, cx);
            match groups.last_mut() {
                Some((group, rows)) if *group == shortcut.group => rows.push(row),
                _ => groups.push((shortcut.group, vec![row])),
            }
        }
        let empty = groups.is_empty().then(|| {
            div()
                .text_color(muted)
                .child(tr("No shortcuts match those filters."))
        });
        let groups = groups.into_iter().map(|(group, rows)| {
            let rows = rows.into_iter().enumerate().map(|(at, row)| {
                row.when(at > 0, |row| {
                    row.border_t_1().border_color(cx.theme().border)
                })
            });
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().font_weight(FontWeight::MEDIUM).child(tr(group)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded_xl()
                        .border_1()
                        .border_color(cx.theme().border)
                        .children(rows),
                )
        });
        let file = files.user.display().to_string();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr("Keyboard shortcuts")),
                        )
                        .child(div().text_color(muted).child(trf(
                            "Customize shortcuts visually or edit {} directly.",
                            &[&file],
                        ))),
                )
                .children(priority.map(|row| {
                    div()
                        .rounded_xl()
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(row)
                }))
                .child(div().flex().flex_wrap().gap_1().children(tabs))
                .children(empty)
                .children(groups),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{Keys, recorded};

    fn keys(list: &[&str]) -> Keys {
        Keys(list.iter().map(|&key| key.to_owned()).collect())
    }

    #[test]
    fn a_recorded_key_replaces_or_adds_and_a_taken_one_is_refused() {
        let none = BTreeMap::new();
        assert_eq!(
            recorded(&none, "NewTab", 0, "ctrl-alt-t"),
            Ok(Some(keys(&["ctrl-alt-t"])))
        );
        assert_eq!(
            recorded(&none, "NewTab", 1, "ctrl-alt-t"),
            Ok(Some(keys(&["ctrl-t", "ctrl-alt-t"])))
        );
        // Its usual key is nothing to write down.
        assert_eq!(recorded(&none, "NewTab", 0, "ctrl-t"), Ok(None));
        assert_eq!(
            recorded(&none, "SelectTab", 0, "ctrl-alt-7"),
            Ok(Some(keys(&["ctrl-alt-1"])))
        );
        for (name, stroke, said) in [
            ("NewTab", "ctrl-shift-d", "Split terminal right"),
            ("NewTab", "ctrl-4", "Select Workspace"),
            ("NewTab", "t", "modifier"),
            ("SelectTab", "alt-t", "number key"),
        ] {
            let refused = recorded(&none, name, 0, stroke).expect_err(stroke);
            assert!(refused.contains(said), "{refused}");
        }
        // Where the terminal has the keys, the list of files has not.
        assert!(recorded(&none, "ExplorerCopyPath", 0, "ctrl-shift-c").is_ok());
    }
}
