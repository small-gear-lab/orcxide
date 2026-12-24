// The actions that switch between tabs and workspaces, their default keys on Linux, and that a new default gives way
// to a key the user chose follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/keybindings/definitions-core-1.ts
//   src/shared/keybindings/definitions-core-2.ts
//   src/shared/keybindings/definitions-core-4.ts
//   src/shared/keybindings/definitions-support.ts
//   src/shared/keybindings/effective.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The shortcuts of the window: what they are unless the configuration says otherwise.

use crate::i18n::trf;
use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::*;

use super::switching::{self, DismissSwitcher, PreviousRecentBack};
use super::{CONTEXT, file_view};

/// One binding for each key of an action.
macro_rules! shortcuts {
    ($($action:ident, $context:expr, [$($key:literal),*];)+) => {
        /// The names of what can be bound, with the keys each has unless told otherwise.
        const DEFAULTS: &[(&str, &[&str])] = &[$((stringify!($action), &[$($key),*])),+];

        fn binding(name: &str, key: &str, cx: &App) -> Option<KeyBinding> {
            $(
                if name == stringify!($action) {
                    use shortcut_names::$action;
                    return load(key, Box::new(<$action>::default()), $context, cx);
                }
            )+
            None
        }
    };
}

fn load(key: &str, action: Box<dyn Action>, context: &str, cx: &App) -> Option<KeyBinding> {
    let context = KeyBindingContextPredicate::parse(context).ok()?;
    KeyBinding::load(key, action, Some(context.into()), false, None, cx).ok()
}

/// The actions whose key names the first of a row of nine: the digits 1 to 9 all go with its modifiers.
const DIGITS: [&str; 2] = ["SelectWorkspace", "SelectTab"];

/// The default keys that came later than the others. One of them that the user gave to another action stays with
/// that one, so that a file that was right before still is.
const YIELDING: &[&str] = &[
    "NextPane",
    "PreviousPane",
    "PreviousWorkspace",
    "NextWorkspace",
    "SelectWorkspace",
    "HistoryBack",
    "HistoryForward",
    "NextTabSameType",
    "PreviousTabSameType",
    "PreviousRecentTab",
    "NextTerminalTab",
    "PreviousTerminalTab",
    "SelectTab",
];

/// The strokes of `key`, each as a text that is the same for the same keys; for a row of digits, all nine of them.
fn strokes(name: &str, key: &str) -> Vec<Vec<String>> {
    let strokes: Vec<String> = key
        .split_whitespace()
        .filter_map(|k| Keystroke::parse_with_os(k, OperatingSystem::Linux).ok())
        .map(|k| format!("{:?} {}", k.modifiers, k.key))
        .collect();
    if !DIGITS.contains(&name) {
        return vec![strokes];
    }
    (1..=9)
        .map(|digit| {
            let mut strokes = strokes.clone();
            if let Some(last) = strokes.last_mut() {
                last.pop();
                last.push_str(&digit.to_string());
            }
            strokes
        })
        .collect()
}

/// The bindings of one key of an action.
fn bindings(name: &str, key: &str, cx: &App) -> Vec<KeyBinding> {
    if !DIGITS.contains(&name) {
        return binding(name, key, cx).into_iter().collect();
    }
    let Some(held) = key.strip_suffix(|c: char| c.is_ascii_digit()) else {
        return Vec::new();
    };
    (1..=9)
        .filter_map(|digit| {
            let action: Box<dyn Action> = if name == "SelectTab" {
                Box::new(switching::SelectTab(digit - 1))
            } else {
                Box::new(switching::SelectWorkspace(digit - 1))
            };
            load(&format!("{held}{digit}"), action, CONTEXT, cx)
        })
        .collect()
}

/// The actions under the names that the configuration uses.
mod shortcut_names {
    pub(super) use super::super::switching::{
        HistoryBack, HistoryForward, NextTabSameType, NextTerminalTab, NextWorkspace,
        PreviousRecentTab, PreviousTabSameType, PreviousTerminalTab, PreviousWorkspace, SelectTab,
        SelectWorkspace,
    };
    pub(super) use super::super::{
        ClosePane, JumpTo, NewTab, NextPane, NextTab, OpenExternally, OpenFile, PreviousPane,
        PreviousTab, ReopenClosedTab, ResumeSession, SearchText, ShowActivity, ShowAutomations,
        ShowBrowser, ShowDiff, ShowFiles, ShowSettings, ShowSkills, ShowTasks, SplitDown,
        SplitRight, StartAgent, ToggleBoard, ToggleChat, ToggleSidebar, ZoomPane,
    };
    pub(super) use super::file_view::Save;
    pub(super) use crate::terminal_view::{ResetSize, ZoomIn, ZoomOut};
}

shortcuts! {
    NewTab, CONTEXT, ["ctrl-shift-t"];
    ReopenClosedTab, CONTEXT, ["ctrl-shift-r"];
    ClosePane, CONTEXT, ["ctrl-shift-w"];
    // With Shift, some keyboards report the character above the bracket.
    NextTab, CONTEXT, ["ctrl-shift-]", "ctrl-}"];
    PreviousTab, CONTEXT, ["ctrl-shift-[", "ctrl-{"];
    NextTabSameType, CONTEXT, ["ctrl-alt-]"];
    PreviousTabSameType, CONTEXT, ["ctrl-alt-["];
    PreviousRecentTab, CONTEXT, ["ctrl-tab"];
    NextTerminalTab, CONTEXT, ["ctrl-pagedown"];
    PreviousTerminalTab, CONTEXT, ["ctrl-pageup"];
    SelectTab, CONTEXT, ["alt-1"];
    PreviousWorkspace, CONTEXT, ["ctrl-shift-up"];
    NextWorkspace, CONTEXT, ["ctrl-shift-down"];
    SelectWorkspace, CONTEXT, ["ctrl-1"];
    HistoryBack, CONTEXT, ["ctrl-alt--", "ctrl-alt-left"];
    HistoryForward, CONTEXT, ["ctrl-alt-=", "ctrl-alt-right"];
    SplitRight, CONTEXT, ["ctrl-shift-d"];
    SplitDown, CONTEXT, ["alt-shift-d"];
    NextPane, CONTEXT, ["ctrl-]"];
    PreviousPane, CONTEXT, ["ctrl-["];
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
    let given: BTreeSet<Vec<String>> = chosen
        .iter()
        .filter(|(_, key)| !key.is_empty())
        .flat_map(|(name, key)| strokes(name, key))
        .collect();
    DEFAULTS
        .iter()
        .flat_map(|&(name, usual)| match chosen.get(name) {
            Some(key) if key.is_empty() => Vec::new(),
            Some(key) => vec![(name, key.as_str())],
            None => usual
                .iter()
                .filter(|key| {
                    !YIELDING.contains(&name)
                        || !strokes(name, key).iter().any(|k| given.contains(k))
                })
                .map(|&key| (name, key))
                .collect(),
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
        let digit = |key: &str| key.ends_with(|c: char| ('1'..='9').contains(&c));
        if DIGITS.contains(&name.as_str()) && !keys.is_empty() && !digit(keys) {
            return Err(trf(
                "keybindings.{}: {} needs a number key from 1 to 9",
                &[name, &format!("{keys:?}")],
            ));
        }
    }
    let mut taken = BTreeMap::new();
    for (name, key) in effective(chosen) {
        for strokes in strokes(name, key) {
            // The two rows of digits may have the same modifiers: the workspaces are taken then.
            if let Some(other) = taken.insert(strokes, name)
                && !(DIGITS.contains(&name) && DIGITS.contains(&other))
            {
                return Err(trf(
                    "keybindings: {} is bound twice, once to {}",
                    &[&format!("{key:?}"), name],
                ));
            }
        }
    }
    Ok(())
}

/// Bind the shortcuts of the window. `chosen` has been checked with [`check_keys`].
pub fn bind_keys_with(cx: &mut App, chosen: &BTreeMap<String, String>) {
    let keys = effective(chosen);
    let mut bound: Vec<KeyBinding> = Vec::new();
    // What is bound later wins: the workspaces over the tabs, when both have the same digits.
    for &(name, key) in keys.iter().filter(|(name, _)| *name != "SelectWorkspace") {
        bound.extend(bindings(name, key, cx));
    }
    for &(name, key) in keys.iter().filter(|(name, _)| *name == "SelectWorkspace") {
        bound.extend(bindings(name, key, cx));
    }
    // Shift goes through the recent tabs the other way.
    for &(_, key) in keys.iter().filter(|(name, _)| *name == "PreviousRecentTab") {
        let back = format!("shift-{key}");
        if !key.contains("shift-") && !keys.iter().any(|(_, taken)| *taken == back) {
            bound.extend(load(&back, Box::new(PreviousRecentBack), CONTEXT, cx));
        }
    }
    bound.extend(load(
        "escape",
        Box::new(DismissSwitcher),
        switching::CONTEXT,
        cx,
    ));
    cx.bind_keys(bound);
    super::browser::bind_keys(cx);
    super::confirm::bind_keys(cx);
    super::explorer::operations::bind_keys(cx);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{DEFAULTS, bindings, check_keys, effective};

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

    #[test]
    fn a_newer_default_gives_way_and_a_row_of_digits_is_nine_keys() {
        // Chosen before the workspaces had it: the file stays right, and the action keeps it.
        let mine = chosen(&[("ShowTasks", "ctrl-3"), ("NewTab", "ctrl-tab")]);
        assert_eq!(check_keys(&mine), Ok(()));
        let keys = effective(&mine);
        assert!(!keys.iter().any(|&(name, _)| name == "SelectWorkspace"));
        assert!(!keys.iter().any(|&(name, _)| name == "PreviousRecentTab"));
        for bad in [
            vec![("SelectTab", "alt-t")],
            vec![("SelectTab", "ctrl-alt-1"), ("NewTab", "ctrl-alt-5")],
        ] {
            assert!(check_keys(&chosen(&bad)).is_err(), "{bad:?}");
        }
        assert_eq!(check_keys(&chosen(&[("SelectTab", "ctrl-4")])), Ok(()));
    }

    #[gpui_kit::test]
    fn every_name_has_its_action(cx: &gpui_kit::TestAppContext) {
        cx.update(|cx| {
            for &(name, usual) in DEFAULTS {
                for key in usual {
                    assert!(!bindings(name, key, cx).is_empty(), "{name} {key}");
                }
            }
        });
    }
}
