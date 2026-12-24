//! The shortcuts of the window: what they are unless the configuration says otherwise.

use crate::i18n::trf;
use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::*;

use super::{
    CONTEXT, ClosePane, JumpTo, NewTab, NextPane, NextTab, OpenExternally, OpenFile, PreviousPane,
    PreviousTab, ReopenClosedTab, ResumeSession, SearchText, ShowActivity, ShowAutomations,
    ShowBrowser, ShowDiff, ShowFiles, ShowSettings, ShowSkills, ShowTasks, SplitDown, SplitRight,
    StartAgent, ToggleBoard, ToggleChat, ToggleSidebar, ZoomPane, file_view,
};

/// One binding for each key of an action.
macro_rules! shortcuts {
    ($($action:ident, $context:expr, [$($key:literal),+];)+) => {
        /// The names of what can be bound, with the keys each has unless told otherwise.
        const DEFAULTS: &[(&str, &[&str])] = &[$((stringify!($action), &[$($key),+])),+];

        fn binding(name: &str, key: &str, cx: &App) -> Option<KeyBinding> {
            $(
                if name == stringify!($action) {
                    use shortcut_names::$action;
                    let context = KeyBindingContextPredicate::parse($context).ok()?;
                    let action = Box::new($action);
                    return KeyBinding::load(key, action, Some(context.into()), false, None, cx).ok();
                }
            )+
            None
        }
    };
}

/// The actions under the names that the configuration uses.
mod shortcut_names {
    pub(super) use super::file_view::Save;
    pub(super) use super::{
        ClosePane, JumpTo, NewTab, NextPane, NextTab, OpenExternally, OpenFile, PreviousPane,
        PreviousTab, ReopenClosedTab, ResumeSession, SearchText, ShowActivity, ShowAutomations,
        ShowBrowser, ShowDiff, ShowFiles, ShowSettings, ShowSkills, ShowTasks, SplitDown,
        SplitRight, StartAgent, ToggleBoard, ToggleChat, ToggleSidebar, ZoomPane,
    };
    pub(super) use crate::terminal_view::{ResetSize, ZoomIn, ZoomOut};
}

shortcuts! {
    NewTab, CONTEXT, ["ctrl-shift-t"];
    ReopenClosedTab, CONTEXT, ["ctrl-shift-r"];
    ClosePane, CONTEXT, ["ctrl-shift-w"];
    // With Shift, some keyboards report the character above the bracket.
    NextTab, CONTEXT, ["ctrl-shift-]", "ctrl-}", "ctrl-pagedown"];
    PreviousTab, CONTEXT, ["ctrl-shift-[", "ctrl-{", "ctrl-pageup"];
    SplitRight, CONTEXT, ["ctrl-shift-d"];
    SplitDown, CONTEXT, ["alt-shift-d"];
    NextPane, CONTEXT, ["ctrl-alt-]"];
    PreviousPane, CONTEXT, ["ctrl-alt-["];
    ZoomPane, CONTEXT, ["ctrl-shift-enter"];
    ToggleSidebar, CONTEXT, ["ctrl-shift-b"];
    ToggleBoard, CONTEXT, ["ctrl-shift-o"];
    JumpTo, CONTEXT, ["ctrl-shift-k"];
    OpenFile, CONTEXT, ["ctrl-shift-p"];
    StartAgent, CONTEXT, ["ctrl-shift-a"];
    ResumeSession, CONTEXT, ["ctrl-shift-h"];
    ShowActivity, CONTEXT, ["ctrl-shift-j"];
    ToggleChat, CONTEXT, ["ctrl-shift-m"];
    ShowDiff, CONTEXT, ["ctrl-shift-g"];
    SearchText, CONTEXT, ["ctrl-shift-s"];
    ShowFiles, CONTEXT, ["ctrl-shift-e"];
    OpenExternally, CONTEXT, ["ctrl-shift-x"];
    ShowAutomations, CONTEXT, ["ctrl-shift-n"];
    ShowBrowser, CONTEXT, ["ctrl-shift-y"];
    ShowSkills, CONTEXT, ["ctrl-shift-l"];
    ShowSettings, CONTEXT, ["ctrl-,"];
    ShowTasks, CONTEXT, ["ctrl-shift-u"];
    // The size of the text of one terminal.
    ZoomIn, crate::terminal_view::CONTEXT, ["ctrl-=", "ctrl-+", "ctrl-shift-+"];
    ZoomOut, crate::terminal_view::CONTEXT, ["ctrl--"];
    ResetSize, crate::terminal_view::CONTEXT, ["ctrl-0"];
    // Only there: a terminal must get its Ctrl+S.
    Save, file_view::CONTEXT, ["ctrl-s"];
}

/// The keys of every action: those of `chosen` in place of the usual ones, none for an empty text.
fn effective(chosen: &BTreeMap<String, String>) -> Vec<(&str, &str)> {
    DEFAULTS
        .iter()
        .flat_map(|&(name, usual)| match chosen.get(name) {
            Some(key) if key.is_empty() => Vec::new(),
            Some(key) => vec![(name, key.as_str())],
            None => usual.iter().map(|&key| (name, key)).collect(),
        })
        .collect()
}

/// What is wrong with the shortcuts that are chosen, if anything.
pub fn check_keys(chosen: &BTreeMap<String, String>) -> Result<(), String> {
    for (name, keys) in chosen {
        if !DEFAULTS.iter().any(|(known, _)| known == name) {
            return Err(trf(
                "keybindings: there is no action {}",
                &[&format!("{name:?}")],
            ));
        }
        for (at, key) in keys.split_whitespace().enumerate() {
            let stroke = Keystroke::parse_with_os(key, OperatingSystem::Linux).map_err(|_| {
                trf(
                    "keybindings.{}: {} is not a key",
                    &[name, &format!("{key:?}")],
                )
            })?;
            let held =
                stroke.modifiers.control || stroke.modifiers.alt || stroke.modifiers.platform;
            let function = stroke.key.len() > 1 && stroke.key.starts_with('f');
            // A key that types would be taken from the terminal.
            if at == 0 && !held && !function {
                return Err(trf(
                    "keybindings.{}: {} needs Ctrl, Alt or Super, as it would be typed otherwise",
                    &[name, &format!("{key:?}")],
                ));
            }
        }
    }
    let mut taken = BTreeSet::new();
    for (name, key) in effective(chosen) {
        let strokes: Vec<String> = key
            .split_whitespace()
            .filter_map(|k| Keystroke::parse_with_os(k, OperatingSystem::Linux).ok())
            .map(|k| format!("{:?} {}", k.modifiers, k.key))
            .collect();
        if !taken.insert(strokes) {
            return Err(trf(
                "keybindings: {} is bound twice, once to {}",
                &[&format!("{key:?}"), name],
            ));
        }
    }
    Ok(())
}

/// Bind the shortcuts of the window. `chosen` has been checked with [`check_keys`].
pub fn bind_keys_with(cx: &mut App, chosen: &BTreeMap<String, String>) {
    let bound: Vec<KeyBinding> = effective(chosen)
        .into_iter()
        .filter_map(|(name, key)| binding(name, key, cx))
        .collect();
    cx.bind_keys(bound);
    super::browser::bind_keys(cx);
    super::confirm::bind_keys(cx);
    super::explorer::operations::bind_keys(cx);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{DEFAULTS, binding, check_keys, effective};

    fn chosen(list: &[(&str, &str)]) -> BTreeMap<String, String> {
        list.iter()
            .map(|&(name, key)| (name.to_owned(), key.to_owned()))
            .collect()
    }

    #[test]
    fn shortcuts_are_changed_removed_and_checked() {
        assert_eq!(check_keys(&chosen(&[])), Ok(()));
        let moved = chosen(&[("NewTab", "ctrl-alt-t"), ("ShowTasks", "")]);
        assert_eq!(check_keys(&moved), Ok(()));
        let keys = effective(&moved);
        assert!(keys.contains(&("NewTab", "ctrl-alt-t")));
        assert!(!keys.iter().any(|&(name, _)| name == "ShowTasks"));
        for bad in [
            ("NewTab", "ctrl-shift-w"),
            ("NewTab", "a"),
            ("NewTab", "ctrl-nothing-at-all-x"),
            ("Fly", "ctrl-alt-f"),
        ] {
            assert!(check_keys(&chosen(&[bad])).is_err(), "{bad:?}");
        }
        // The key of an action that is removed is free for another.
        let freed = chosen(&[("ClosePane", ""), ("NewTab", "ctrl-shift-w")]);
        assert_eq!(check_keys(&freed), Ok(()));
    }

    #[gpui_kit::test]
    fn every_name_has_its_action(cx: &gpui_kit::TestAppContext) {
        cx.update(|cx| {
            for &(name, usual) in DEFAULTS {
                for key in usual {
                    assert!(binding(name, key, cx).is_some(), "{name} {key}");
                }
            }
        });
    }
}
