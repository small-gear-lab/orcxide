// The records of `window list`, the keys of windows and what `tab move` refuses follow Orca
// (https://github.com/stablyai/orca), commit ac959917b: `src/cli/windows/window-commands.ts` and
// `src/cli/windows/tab-window-move-command.ts`.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the command line asks about the windows: which are open, to come to one, and to move a tab between them.

use std::path::PathBuf;

use gpui_kit::*;
use serde_json::{Value, json};

use super::Workbench;
use super::windows::{Destination, MAIN, Moved};
use crate::layout::Id;
use crate::requests::{self, Asked, TabTarget};

/// What the command line calls a window.
fn key_of(number: u32) -> String {
    if number == MAIN {
        "main".to_owned()
    } else {
        format!("window-{number}")
    }
}

/// The number of the window and of the tab that a tab id names: `7` of the main window, `2.7` of window 2.
fn tab_of(id: &str) -> Option<(u32, Id)> {
    let (window, tab) = id.split_once('.').unwrap_or(("0", id));
    Some((window.parse().ok()?, tab.parse().ok()?))
}

/// Why a tab did not move; the command line says it in words, unless the window has some.
fn refused(code: &str, why: Option<&str>) -> Value {
    json!({"error": {"code": code, "message": why}})
}

impl Workbench {
    /// Every window, the main one first.
    fn all_windows(&self, cx: &App) -> Vec<(u32, Entity<Self>, AnyWindowHandle)> {
        let others = self.other_windows(cx);
        let mut all: Vec<_> = others
            .into_iter()
            .map(|o| (o.number, o.workbench, o.window))
            .collect();
        if let Some(own) = self.own_window(cx) {
            all.push(own);
        }
        all.sort_by_key(|(number, ..)| *number);
        all
    }

    /// Answer in a later turn, when no window is being worked on.
    pub(super) fn asked_of_windows(&self, asked: Asked, cx: &mut Context<Self>) {
        let Some(listener) = self.requests.as_ref().and_then(|l| l.try_clone().ok()) else {
            return;
        };
        let this = cx.entity();
        cx.defer(move |cx| {
            let windows = this.read(cx).all_windows(cx);
            let (reply, said) = match asked {
                Asked::Windows { reply } => (reply, listed(&this, &windows, cx)),
                Asked::Notes { page, reply } => {
                    // The notes are with the window whose browser they were made in.
                    let mut found = windows
                        .iter()
                        .map(|(_, workbench, _)| workbench.read(cx).unsent_notes(&page));
                    let none = json!({"annotations": [], "markdown": ""});
                    (reply, found.find_map(|notes| notes).unwrap_or(none))
                }
                Asked::FocusWindow { window, reply } => {
                    let found = windows.iter().find(|(n, ..)| key_of(*n) == window);
                    let focused = found.is_some_and(|(.., handle)| {
                        let raise = |_, window: &mut Window, _: &mut App| window.activate_window();
                        handle.update(cx, raise).is_ok()
                    });
                    (reply, json!({"focused": focused}))
                }
                Asked::MoveTab {
                    tab,
                    to,
                    focus,
                    reply,
                } => (reply, move_tab(&windows, &tab, &to, focus, cx)),
                _ => return,
            };
            requests::answer(&listener, &reply, &said);
        });
    }
}

type Windows = [(u32, Entity<Workbench>, AnyWindowHandle)];

/// A record for each window.
fn listed(main: &Entity<Workbench>, windows: &Windows, cx: &mut App) -> Value {
    let records: Vec<Value> = windows
        .iter()
        .map(|(number, workbench, handle)| {
            let focused = handle
                .update(cx, |_, window, _| window.is_window_active())
                .unwrap_or_default();
            let (kind, title) = if *number == MAIN {
                ("main", "Main Window".to_owned())
            } else {
                let held = workbench.read(cx);
                let namer = main.read(cx);
                (held.window_kind(), namer.name_of_held(held))
            };
            json!({"windowKey": key_of(*number), "kind": kind, "title": title, "live": true,
                "focused": focused})
        })
        .collect();
    json!({"windows": records})
}

impl Workbench {
    /// What a window beside the main one is of, by what it holds.
    fn window_kind(&self) -> &'static str {
        let held: Vec<Option<PathBuf>> = self
            .workspaces
            .iter()
            .filter(|w| self.holds(w.path.as_deref()))
            .map(|w| w.path.clone())
            .collect();
        match held.as_slice() {
            [only] if self.bot_of(only.as_deref()).is_some() => "bot",
            [_] => "workspace",
            _ => "project",
        }
    }

    /// The workspace of the tab `id`, and what moves for it.
    fn tab_to_move(&self, id: Id) -> Option<(Option<PathBuf>, Moved)> {
        let terminal = self
            .workspaces
            .iter()
            .find(|w| w.tabs.iter().any(|tab| tab.id == id));
        if let Some(workspace) = terminal {
            return Some((workspace.path.clone(), Moved::Tab(id)));
        }
        let file = self.files.iter().find(|file| file.id == id)?;
        Some((file.workspace.clone(), Moved::File(id)))
    }
}

/// Move the tab that `id` names; what is answered is the key of the window it went to.
fn move_tab(windows: &Windows, id: &str, to: &TabTarget, focus: bool, cx: &mut App) -> Value {
    let missing = || refused("tab_not_found", None);
    let Some((number, tab)) = tab_of(id) else {
        return missing();
    };
    let Some((_, source, _)) = windows.iter().find(|(n, ..)| *n == number) else {
        return missing();
    };
    let Some((workspace, moved)) = source.read(cx).tab_to_move(tab) else {
        return missing();
    };
    let destination = match to {
        TabTarget::NewWindow => Destination::New,
        TabTarget::Back => Destination::Window(MAIN),
        TabTarget::Window(key) => {
            let found = windows.iter().find(|(n, ..)| key_of(*n) == *key);
            // The main window shows any workspace; another only those it has.
            let shows = found.filter(|(n, workbench, _)| {
                *n == MAIN || workbench.read(cx).holds(workspace.as_deref())
            });
            let Some((n, ..)) = shows else {
                return refused("invalid_target", None);
            };
            Destination::Window(*n)
        }
    };
    if destination == Destination::Window(number) {
        return json!({"windowKey": key_of(number)});
    }
    if let Some(why) = source.read(cx).refuses_to_move(&moved, cx) {
        return refused("target_failed", Some(&why));
    }
    Workbench::carry(source.clone(), moved, destination, focus, cx).map_or_else(
        || refused("item_not_found", None),
        |number| json!({"windowKey": key_of(number)}),
    )
}

#[cfg(test)]
mod tests {
    use super::{MAIN, key_of, tab_of};

    #[test]
    fn the_keys_of_windows_and_tabs_are_read() {
        assert_eq!(key_of(MAIN), "main");
        assert_eq!(key_of(2), "window-2");
        assert_eq!(tab_of("7"), Some((0, 7)));
        assert_eq!(tab_of("2.7"), Some((2, 7)));
        assert_eq!(tab_of("term_1"), None);
    }
}
