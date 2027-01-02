// The names and the order of the actions, their default keys on Linux, and that a new default gives way to a key the
// user chose follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/keybindings/definitions-core-1.ts
//   src/shared/keybindings/definitions-core-2.ts
//   src/shared/keybindings/definitions-core-3.ts
//   src/shared/keybindings/definitions-core-4.ts
//   src/shared/keybindings/definitions-support.ts
//   src/shared/keybindings/effective.ts
//   src/shared/keybindings/formatting.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The shortcuts of the window: what they are unless the configuration says otherwise.

use std::any::TypeId;
use std::collections::BTreeMap;
use std::sync::LazyLock;

use gpui_kit::*;
use orcxide_core::AGENTS;
use serde::{Deserialize, Serialize};

use super::double_tap::Tapped;
use super::explorer::operations;
use super::switching::{self, DismissSwitcher, PreviousRecentBack};
use super::{CONTEXT, bot_items, browser, diff, file_view, settings};
use crate::config::ShortcutPriority;
use crate::i18n::trf;
use crate::terminal_view;

/// The keys that the configuration gives an action: one or several, and an empty text for none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Written", into = "Written")]
pub struct Keys(pub Vec<String>);

/// [`Keys`] as they are in the file.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Written {
    One(String),
    Several(Vec<String>),
}

impl From<Written> for Keys {
    fn from(written: Written) -> Self {
        let mut keys = match written {
            Written::One(key) => vec![key],
            Written::Several(keys) => keys,
        };
        keys.retain(|key| !key.is_empty());
        Self(keys)
    }
}

impl From<Keys> for Written {
    fn from(Keys(mut keys): Keys) -> Self {
        match keys.len() {
            0 => Self::One(String::new()),
            1 => Self::One(keys.remove(0)),
            _ => Self::Several(keys),
        }
    }
}

/// An action that can be bound.
pub(super) struct Shortcut {
    /// Its name in the configuration.
    pub(super) name: &'static str,
    pub(super) title: &'static str,
    pub(super) group: &'static str,
    context: &'static str,
    usual: &'static [&'static str],
}

/// A new tab with the agent at this place of [`AGENTS`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Action)]
#[action(namespace = workbench, no_json)]
pub(super) struct NewTabOfAgent(pub(super) usize);

/// Before the agent's id in the name of its shortcut.
pub(super) const AGENT_TAB: &str = "NewAgentTab-";

fn agent_of(name: &str) -> Option<usize> {
    let id = name.strip_prefix(AGENT_TAB)?;
    AGENTS.iter().position(|agent| agent.id == id)
}

/// What can be bound, in the order of the list, with the keys each has unless told otherwise: those written here,
/// then "New <agent> tab" for each agent, which has no key of its own, as in Orca.
pub(super) static SHORTCUTS: LazyLock<Vec<Shortcut>> = LazyLock::new(|| {
    // Made once, so that a row of an agent is like the others: its words live as long as the program.
    let kept = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
    let agents = AGENTS.iter().map(|agent| Shortcut {
        name: kept(format!("{AGENT_TAB}{}", agent.id)),
        title: kept(format!("New {} tab", agent.name)),
        group: "Agents",
        context: CONTEXT,
        usual: &[],
    });
    let listed = LISTED.iter().map(|shortcut| Shortcut { ..*shortcut });
    listed.chain(agents).collect()
});

/// One binding for each key of an action.
macro_rules! shortcuts {
    ($($group:literal {$($action:ident, $title:literal, $context:expr, [$($key:expr),*];)+})+) => {
        const LISTED: &[Shortcut] = &[$($(Shortcut {
            name: stringify!($action),
            title: $title,
            group: $group,
            context: $context,
            usual: &[$($key),*],
        }),+),+];

        fn binding(name: &str, key: &str, cx: &App) -> Option<KeyBinding> {
            if let Some(at) = agent_of(name) {
                return load(key, Box::new(NewTabOfAgent(at)), CONTEXT, cx);
            }
            $($(
                if name == stringify!($action) {
                    use shortcut_names::$action;
                    return load(key, Box::new(<$action>::default()), $context, cx);
                }
            )+)+
            None
        }

        /// The action of a name, to do it without its key.
        pub(super) fn action_of(name: &str) -> Option<Box<dyn Action>> {
            if let Some(at) = agent_of(name) {
                return Some(Box::new(NewTabOfAgent(at)));
            }
            $($(
                if name == stringify!($action) {
                    use shortcut_names::$action;
                    return Some(Box::new(<$action>::default()));
                }
            )+)+
            None
        }

        /// The types of the actions whose keys are bound here.
        fn bound_here() -> Vec<TypeId> {
            $($(use shortcut_names::$action;)+)+
            vec![
                $($(TypeId::of::<$action>(),)+)+
                TypeId::of::<PreviousRecentBack>(),
                TypeId::of::<DismissSwitcher>(),
                TypeId::of::<NewTabOfAgent>(),
            ]
        }
    };
}

fn load(key: &str, action: Box<dyn Action>, context: &str, cx: &App) -> Option<KeyBinding> {
    let context = KeyBindingContextPredicate::parse(context).ok()?;
    KeyBinding::load(key, action, Some(context.into()), false, None, cx).ok()
}

/// The actions whose key names the first of a row of nine: the digits 1 to 9 all go with its modifiers.
pub(super) const DIGITS: [&str; 2] = ["SelectWorkspace", "SelectTab"];

/// The default keys that came later than the others. One of them that the user gave to another action stays with
/// that one, so that a file that was right before still is.
const YIELDING: &[&str] = &[
    "ToggleDictation",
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
    "NavigateBack",
    "NavigateForward",
    "GoToSymbol",
    "GoToDefinition",
    "PeekDefinition",
    "GoToReferences",
    "TriggerParameterHints",
    "ShowCompletions",
    "OpenFile",
    "JumpTo",
    "ToggleSidebar",
    "ToggleFloatingTerminal",
    "ShowBrowser",
    "NewTab",
    "ReopenClosedTab",
    "ClosePane",
    "CloseTab",
    "NewWorktree",
    "DeleteWorktree",
    "ToggleRightSidebar",
    "CollapseProjects",
    "ResumeSession",
    "CloseAllEditorTabs",
    "ToggleMarkdownPreview",
    "ToggleWordWrap",
    "PreviousChange",
    "NextChange",
    "FocusWorktreeList",
    "BrowserBack",
    "BrowserForward",
    "BrowserReload",
    "BrowserHardReload",
    "BrowserAddressBar",
    "BrowserGrab",
    "BrowserAnnotate",
    "AddReviewNote",
    "CopyContext",
    "ToggleDotfiles",
    "SearchSettings",
    "OpenPlugins",
    "FindInEditor",
    "ReplaceInEditor",
    "FindInChat",
    "IncreaseReasoningEffort",
    "DecreaseReasoningEffort",
    "BotItemBack",
    "BotItemPrevious",
    "BotItemNext",
    "CopyTerminalSelection",
    "PasteIntoTerminal",
    "ToggleChat",
    "SearchText",
    "SearchTerminal",
    "NewBrowserTab",
    "NewEmulatorTab",
    "NewMarkdownTab",
    "OpenMarkdownTab",
    "ToggleFullScreen",
    "AppZoomIn",
    "AppZoomOut",
    "AppZoomReset",
];

/// Of each pair the first is in one view, where it is used in place of the second, which works elsewhere. Orca has
/// the same keys for them.
const BENEATH: [(&str, &str); 9] = [
    ("ClosePane", "CloseTab"),
    ("BrowserAddressBar", "ToggleRightSidebar"),
    ("AddReviewNote", "SelectAllTerminal"),
    ("ZoomIn", "AppZoomIn"),
    ("ZoomOut", "AppZoomOut"),
    ("ResetSize", "AppZoomReset"),
    ("BrowserZoomIn", "AppZoomIn"),
    ("BrowserZoomOut", "AppZoomOut"),
    ("BrowserZoomReset", "AppZoomReset"),
];

/// Where a text is shown that has lines to wrap.
const TEXT_SHOWN: &str = "FileView || DiffView";
/// In a chat, before the keys of its composer.
const IN_CHAT: &str = "(NativeChat > Input) || NativeChat";
/// In the editor, before its own keys, and in the other views of a file.
const IN_EDITOR: &str = "(FileView > Input) || FileView || PdfDiff";
const EDITOR_INPUT: &str = "FileView > Input";

/// The strokes of `key`, each as a text that is the same for the same keys; for a row of digits, all nine of them.
fn strokes(name: &str, key: &str) -> Vec<Vec<String>> {
    if Tapped::of_key(key).is_some() {
        return vec![vec![key.to_owned()]];
    }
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
    // No keystroke does it: the window watches the modifiers.
    if Tapped::of_key(key).is_some() {
        return Vec::new();
    }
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
    pub(super) use super::super::bot_items::{BotItemBack, BotItemNext, BotItemPrevious};
    pub(super) use super::super::browser::{
        BrowserAddressBar, BrowserAnnotate, BrowserBack, BrowserForward, BrowserGrab,
        BrowserHardReload, BrowserReload, BrowserZoomIn, BrowserZoomOut, BrowserZoomReset,
        FindInBrowser, ShowBrowserHistory,
    };
    pub(super) use super::super::chat::{
        DecreaseReasoningEffort, FindInChat, IncreaseReasoningEffort,
    };
    pub(super) use super::super::code::{GoToSymbol, NavigateBack, NavigateForward};
    pub(super) use super::super::dashboard::ToggleDashboard;
    pub(super) use super::super::file_view::{FindInEditor, ReplaceInEditor};
    pub(super) use super::super::file_view::{
        GoToReferences, PeekDefinition, TriggerParameterHints,
    };
    pub(super) use super::super::keybound::{
        AddReviewNote, AppZoomIn, AppZoomOut, AppZoomReset, CopyContext, FocusWorktreeList,
        MaximizeFloating, MinimizeFloating, MoveTabLeft, MoveTabRight, NewAgentTab,
        NewBrowserSplitRight, NewBrowserTab, NewEmulatorTab, NewMarkdownTab, OpenMarkdownTab,
        OpenPlugins, RenameTab, RenameWorktree, SearchPage, SearchSettings, SendReviewNotes,
        ShowChecks, ShowPorts, ToggleChangesView, ToggleChildWorkspaces, ToggleFullScreen,
        ToggleQuickCommands, ToggleSleeping, ToggleStatusBar,
    };
    pub(super) use super::super::switching::{
        HistoryBack, HistoryForward, NextTabSameType, NextTerminalTab, NextWorkspace,
        PreviousRecentTab, PreviousTabSameType, PreviousTerminalTab, PreviousWorkspace, SelectTab,
        SelectWorkspace,
    };
    pub(super) use super::super::{ClearPaneTitle, CopySessionId, EqualizePanes, SetPaneTitle};
    pub(super) use super::super::{
        CloseAllEditorTabs, CollapseProjects, DeleteWorktree, NewWorktree, NextChange,
        PreviousChange, ToggleMarkdownPreview, ToggleRightSidebar, ToggleWordWrap,
    };
    pub(super) use super::super::{
        ClosePane, CloseTab, JumpTo, NewTab, NextPane, NextTab, OpenExternally, OpenFile,
        PreviousPane, PreviousTab, ReopenClosedTab, ResumeSession, SearchText, ShowActivity,
        ShowAutomations, ShowBrowser, ShowDiff, ShowFiles, ShowSettings, ShowSkills, ShowTasks,
        SplitDown, SplitRight, StartAgent, ToggleBoard, ToggleChat, ToggleDictation,
        ToggleFloatingTerminal, ToggleSidebar, ZoomPane,
    };
    pub(super) use super::file_view::Save;
    pub(super) use super::operations::{
        CopyPath as ExplorerCopyPath, CopyRelativePath as ExplorerCopyRelativePath,
        DeleteChosen as ExplorerDelete, RedoFiles as ExplorerRedo, ToggleDotfiles,
        UndoFiles as ExplorerUndo,
    };
    pub(super) use super::terminal_view::{
        ClearScreen as ClearTerminal, CopySelection as CopyTerminalSelection,
        Paste as PasteIntoTerminal, Search as SearchTerminal, SelectAll as SelectAllTerminal,
    };
    pub(super) use crate::terminal_view::{ResetSize, ZoomIn, ZoomOut};
    pub(super) use gpui_kit::component::input::{GoToDefinition, ShowCompletions};
}

shortcuts! {
    "Global" {
        NewWorktree, "Create worktree", CONTEXT, ["ctrl-n", "ctrl-shift-n"];
        DeleteWorktree, "Delete Selected Workspace", CONTEXT, ["ctrl-shift-backspace"];
        OpenFile, "Go to File", CONTEXT, ["ctrl-p"];
        ShowSettings, "Open Settings", CONTEXT, [];
        ToggleDictation, "Dictation", CONTEXT, ["ctrl-e"];
        JumpTo, "Search everything", CONTEXT, ["ctrl-k"];
        PreviousWorkspace, "Previous worktree", CONTEXT, ["ctrl-shift-up"];
        NextWorkspace, "Next worktree", CONTEXT, ["ctrl-shift-down"];
        SelectWorkspace, "Select Workspace 1–9", CONTEXT, ["ctrl-1"];
        HistoryBack, "Worktree history back", CONTEXT, ["ctrl-alt--", "ctrl-alt-left"];
        HistoryForward, "Worktree history forward", CONTEXT, ["ctrl-alt-=", "ctrl-alt-right"];
        ToggleSidebar, "Toggle Sidebar", CONTEXT, ["ctrl-b"];
        ToggleRightSidebar, "Toggle Right Sidebar", CONTEXT, ["ctrl-l"];
        CollapseProjects, "Collapse / Expand All Projects", CONTEXT, ["ctrl-shift-h"];
        ToggleBoard, "Toggle Workspace Board", CONTEXT, [];
        ToggleDashboard, "Toggle Agent Dashboard", CONTEXT, [];
        ShowTasks, "Open Tasks", CONTEXT, [];
        ShowFiles, "Show Explorer", CONTEXT, ["ctrl-shift-e"];
        SearchText, "Show Search", CONTEXT, ["ctrl-shift-f"];
        ShowDiff, "Show Source Control", CONTEXT, ["ctrl-shift-g"];
        StartAgent, "Start an agent", CONTEXT, [];
        ResumeSession, "Resume a session", CONTEXT, [];
        ShowActivity, "Show activity", CONTEXT, [];
        ToggleFloatingTerminal, "Toggle Floating Terminal", CONTEXT, ["ctrl-alt-a"];
        ShowAutomations, "Open Automations", CONTEXT, [];
        ShowBrowser, "Open Browser", CONTEXT, [];
        ShowSkills, "Open Skills", CONTEXT, [];
        OpenExternally, "Open in external editor", CONTEXT, [];
        RenameWorktree, "Rename worktree", CONTEXT, [];
        ShowChecks, "Show Checks", CONTEXT, [];
        ShowPorts, "Show Ports", CONTEXT, [];
        ToggleSleeping, "Toggle Sleeping Workspaces", CONTEXT, [];
        ToggleChildWorkspaces, "Toggle Child Workspaces", CONTEXT, [];
        // With Shift, some keyboards report the character above the digit.
        FocusWorktreeList, "Focus worktree list", CONTEXT, ["ctrl-shift-0", "ctrl-)"];
        SendReviewNotes, "Send Review Notes to Agent", CONTEXT, [];
        OpenPlugins, "Open Plugins", CONTEXT, ["ctrl-shift-y"];
        ToggleQuickCommands, "Toggle Quick Commands menu", CONTEXT, [];
        ToggleFullScreen, "Toggle Full Screen", CONTEXT, ["f11"];
        ToggleStatusBar, "Show Status Bar", CONTEXT, [];
        // The size of the whole window, where no view has a size of its own.
        AppZoomIn, "Zoom In", CONTEXT, ["ctrl-=", "ctrl-+", "ctrl-shift-+"];
        AppZoomOut, "Zoom Out", CONTEXT, ["ctrl--"];
        AppZoomReset, "Reset Size", CONTEXT, ["ctrl-0"];
        MaximizeFloating, "Maximize floating workspace panel", CONTEXT, [];
        MinimizeFloating, "Minimize floating workspace panel", CONTEXT, [];
        SearchPage, "Search this page", super::page_search::CONTEXT, ["ctrl-f"];
    }
    "Tabs" {
        NewTab, "New terminal tab", CONTEXT, ["ctrl-t"];
        NewAgentTab, "New agent tab (default agent)", CONTEXT, [];
        NewBrowserTab, "New browser tab", CONTEXT, ["ctrl-shift-b"];
        NewBrowserSplitRight, "New browser tab in right split", CONTEXT, [];
        NewEmulatorTab, "New mobile emulator tab", CONTEXT, [];
        NewMarkdownTab, "New markdown tab", CONTEXT, ["ctrl-shift-m"];
        OpenMarkdownTab, "Open markdown tab", CONTEXT, ["ctrl-shift-o"];
        RenameTab, "Rename active tab", CONTEXT, [];
        CloseTab, "Close active tab", CONTEXT, ["ctrl-w"];
        ReopenClosedTab, "Reopen closed tab", CONTEXT, ["ctrl-shift-t"];
        CloseAllEditorTabs, "Close all editor tabs", CONTEXT, ["ctrl-alt-w"];
        MoveTabLeft, "Move active tab left", CONTEXT, [];
        MoveTabRight, "Move active tab right", CONTEXT, [];
    }
    "Tab Navigation" {
        NextTabSameType, "Next tab (same type)", CONTEXT, ["ctrl-alt-]"];
        PreviousTabSameType, "Previous tab (same type)", CONTEXT, ["ctrl-alt-["];
        // With Shift, some keyboards report the character above the bracket.
        NextTab, "Next tab (all types)", CONTEXT, ["ctrl-shift-]", "ctrl-}"];
        PreviousTab, "Previous tab (all types)", CONTEXT, ["ctrl-shift-[", "ctrl-{"];
        PreviousRecentTab, "Previous recent tab", CONTEXT, ["ctrl-tab"];
        NextTerminalTab, "Next terminal tab", CONTEXT, ["ctrl-pagedown"];
        PreviousTerminalTab, "Previous terminal tab", CONTEXT, ["ctrl-pageup"];
        SelectTab, "Select tab 1–9", CONTEXT, ["alt-1"];
    }
    "Editors" {
        // Only there: a terminal must get its Ctrl+S.
        Save, "Save File", file_view::CONTEXT, ["ctrl-s"];
        ToggleMarkdownPreview, "Show Markdown Preview", file_view::CONTEXT, ["ctrl-shift-v"];
        ToggleWordWrap, "Toggle Word Wrap", TEXT_SHOWN, ["alt-z"];
        PreviousChange, "Go to Previous Change", diff::CONTEXT, ["shift-f7"];
        NextChange, "Go to Next Change", diff::CONTEXT, ["f7"];
        ToggleChangesView, "Toggle Changes View", TEXT_SHOWN, [];
        CopyContext, "Copy Context", file_view::CONTEXT, ["ctrl-alt-c"];
        AddReviewNote, "Add Review Note", diff::CONTEXT, ["ctrl-shift-a"];
        NavigateBack, "Navigate Back", IN_EDITOR, ["alt-left"];
        NavigateForward, "Navigate Forward", IN_EDITOR, ["alt-right"];
        GoToSymbol, "Go to Symbol in Workspace", IN_EDITOR, ["ctrl-shift-s"];
        GoToDefinition, "Go to Definition", IN_EDITOR, ["f12"];
        ShowCompletions, "Trigger Suggest", IN_EDITOR, ["ctrl-space"];
        FindInEditor, "Find in editor", IN_EDITOR, ["ctrl-f"];
        ReplaceInEditor, "Replace in editor", IN_EDITOR, ["ctrl-h"];
        PeekDefinition, "Peek Definition", IN_EDITOR, ["ctrl-shift-f10"];
        GoToReferences, "Go to References", IN_EDITOR, ["shift-f12"];
        TriggerParameterHints, "Trigger Parameter Hints", IN_EDITOR, ["ctrl-shift-space"];
    }
    "File Explorer" {
        ExplorerCopyPath, "Copy file path", operations::CONTEXT, ["alt-shift-c"];
        ExplorerCopyRelativePath, "Copy relative file path", operations::CONTEXT, ["ctrl-alt-shift-c"];
        ExplorerDelete, "Delete file", operations::CONTEXT, ["delete"];
        ToggleDotfiles, "Toggle dotfiles", operations::CONTEXT, ["ctrl-shift-.", "ctrl->"];
        ExplorerUndo, "Undo file operation", operations::CONTEXT, ["ctrl-z"];
        ExplorerRedo, "Redo file operation", operations::CONTEXT, ["ctrl-shift-z", "ctrl-y"];
    }
    "Terminal Panes" {
        CopyTerminalSelection, "Copy terminal selection", terminal_view::CONTEXT, [terminal_view::COPY_KEYS[0], terminal_view::COPY_KEYS[1]];
        PasteIntoTerminal, "Paste into terminal", terminal_view::CONTEXT, [terminal_view::PASTE_KEYS[0], terminal_view::PASTE_KEYS[1], terminal_view::PASTE_KEYS[2]];
        SearchTerminal, "Search active pane", terminal_view::CONTEXT, [terminal_view::SEARCH_KEY];
        SelectAllTerminal, "Select all terminal text", terminal_view::CONTEXT, ["ctrl-shift-a"];
        ClearTerminal, "Clear active pane", terminal_view::CONTEXT, [];
        EqualizePanes, "Equalize pane sizes", CONTEXT, [];
        SetPaneTitle, "Set Title…", CONTEXT, [];
        ClearPaneTitle, "Clear Pane Title", CONTEXT, [];
        CopySessionId, "Copy Session ID", CONTEXT, [];
        NextPane, "Focus next pane", CONTEXT, ["ctrl-]"];
        PreviousPane, "Focus previous pane", CONTEXT, ["ctrl-["];
        ZoomPane, "Expand / collapse pane", CONTEXT, ["ctrl-shift-enter"];
        ClosePane, "Close active pane", terminal_view::CONTEXT, ["ctrl-w"];
        SplitRight, "Split terminal right", CONTEXT, ["ctrl-shift-d"];
        SplitDown, "Split terminal down", CONTEXT, ["alt-shift-d"];
        // The size of the text of one terminal.
        ZoomIn, "Zoom In", terminal_view::CONTEXT, ["ctrl-=", "ctrl-+", "ctrl-shift-+"];
        ZoomOut, "Zoom Out", terminal_view::CONTEXT, ["ctrl--"];
        ResetSize, "Reset Size", terminal_view::CONTEXT, ["ctrl-0"];
    }
    "Browser" {
        FindInBrowser, "Find in Browser", browser::VIEW, ["ctrl-f"];
        ShowBrowserHistory, "Show Browser History", browser::VIEW, ["ctrl-h"];
        BrowserZoomIn, "Zoom In", browser::VIEW, ["ctrl-=", "ctrl-+", "ctrl-shift-+"];
        BrowserZoomOut, "Zoom Out", browser::VIEW, ["ctrl--"];
        BrowserZoomReset, "Reset Size", browser::VIEW, ["ctrl-0"];
        BrowserBack, "Go Back in Browser", browser::VIEW, ["alt-left"];
        BrowserForward, "Go Forward in Browser", browser::VIEW, ["alt-right"];
        BrowserReload, "Reload Browser Page", browser::VIEW, ["ctrl-r"];
        BrowserHardReload, "Hard Reload Browser Page", browser::VIEW, ["ctrl-shift-r"];
        BrowserAddressBar, "Focus Browser Address Bar", browser::VIEW, ["ctrl-l"];
        BrowserGrab, "Grab Page Element", browser::VIEW, ["ctrl-c"];
        BrowserAnnotate, "Annotate Page Element", browser::VIEW, ["alt-shift-n"];
    }
    "Settings" {
        SearchSettings, "Search Settings", settings::CONTEXT, ["ctrl-f"];
    }
    "Chat" {
        FindInChat, "Find in chat", IN_CHAT, ["ctrl-f"];
        IncreaseReasoningEffort, "Increase reasoning effort", IN_CHAT, ["shift-up"];
        DecreaseReasoningEffort, "Decrease reasoning effort", IN_CHAT, ["shift-down"];
        ToggleChat, "Switch between Chat UI and terminal", CONTEXT, ["ctrl-shift-f11", "ctrl-shift-j"];
    }
    "Bots" {
        BotItemBack, "Back to items", bot_items::ITEM_CONTEXT, ["alt-left"];
        BotItemPrevious, "Previous item", bot_items::ITEM_CONTEXT, ["ctrl-alt-up"];
        BotItemNext, "Next item", bot_items::ITEM_CONTEXT, ["ctrl-alt-down"];
    }
}

/// The actions that `chosen` gives the modifier pressed twice to.
pub(super) fn tapped_actions(
    tapped: Tapped,
    chosen: &BTreeMap<String, Keys>,
) -> Vec<Box<dyn Action>> {
    effective(chosen)
        .into_iter()
        .filter(|&(_, key)| key == tapped.key())
        .filter_map(|(name, _)| action_of(name))
        .collect()
}

/// The keys of every action: those of `chosen` in place of the usual ones.
fn effective(chosen: &BTreeMap<String, Keys>) -> Vec<(&'static str, &str)> {
    SHORTCUTS
        .iter()
        .flat_map(|shortcut| {
            keys_of(shortcut.name, chosen)
                .into_iter()
                .map(|key| (shortcut.name, key))
        })
        .collect()
}

fn shortcut(name: &str) -> Option<&'static Shortcut> {
    SHORTCUTS.iter().find(|shortcut| shortcut.name == name)
}

/// The keys of an action. A newer default that `chosen` gives to another action is not one of them.
pub(super) fn keys_of<'a>(name: &str, chosen: &'a BTreeMap<String, Keys>) -> Vec<&'a str> {
    if let Some(keys) = chosen.get(name) {
        return keys.0.iter().map(String::as_str).collect();
    }
    let usual = shortcut(name).map_or_default(|shortcut| shortcut.usual);
    let free = |key: &&str| !YIELDING.contains(&name) || holder(name, key, chosen).is_none();
    usual.iter().copied().filter(free).collect()
}

/// The keys of an action as they are unless told otherwise.
pub(super) fn usual(name: &str) -> &'static [&'static str] {
    shortcut(name).map_or_default(|shortcut| shortcut.usual)
}

/// Whether the keys of two actions can be pressed at the same place: the window's work everywhere in it.
fn meet(one: &str, other: &str) -> bool {
    let context = |name| shortcut(name).map(|shortcut| shortcut.context);
    let (one_context, other_context) = (context(one), context(other));
    // The two rows of digits may have the same modifiers: the workspaces are taken then.
    let digits = DIGITS.contains(&one) && DIGITS.contains(&other);
    let beneath = BENEATH
        .iter()
        .any(|&(a, b)| [a, b] == [one, other] || [b, a] == [one, other]);
    if digits || beneath {
        return false;
    }
    one_context.is_some_and(|one| {
        let other = other_context.unwrap_or_default();
        one.split(" || ")
            .any(|one| other.split(" || ").any(|o| o == one))
    }) || one_context == Some(CONTEXT)
        || other_context == Some(CONTEXT)
}

/// The action that `chosen` gives `key` to, or a part of it, where `name` would take it.
fn holder(name: &str, key: &str, chosen: &BTreeMap<String, Keys>) -> Option<&'static str> {
    let wanted = strokes(name, key);
    SHORTCUTS
        .iter()
        .map(|shortcut| shortcut.name)
        .find(|other| {
            *other != name
                && meet(name, other)
                && chosen.get(*other).is_some_and(|keys| {
                    let mut taken = keys.0.iter().flat_map(|key| strokes(other, key));
                    taken.any(|taken| wanted.contains(&taken))
                })
        })
}

/// The other action that has `key` of `name` now, by choice or as usual.
pub(super) fn taken_by(
    name: &str,
    key: &str,
    chosen: &BTreeMap<String, Keys>,
) -> Option<&'static str> {
    let wanted = strokes(name, key);
    effective(chosen)
        .into_iter()
        .find(|&(other, taken)| {
            other != name
                && meet(name, other)
                && strokes(other, taken).iter().any(|k| wanted.contains(k))
        })
        .map(|(other, _)| other)
}

/// The action that took a default key of `name`, so that it is not bound.
pub(super) fn yielded_to(
    name: &str,
    chosen: &BTreeMap<String, Keys>,
) -> Option<(&'static str, &'static str)> {
    if chosen.contains_key(name) || !YIELDING.contains(&name) {
        return None;
    }
    let lost = |key: &&'static str| Some((*key, holder(name, key, chosen)?));
    usual(name).iter().find_map(lost)
}

/// Whether `key`, a single stroke, can be given to the action.
pub(super) fn check_key(name: &str, key: &str) -> Result<(), Refused> {
    if Tapped::of_key(key).is_some() {
        let row = DIGITS.contains(&name);
        return if row {
            Err(Refused::NeedsDigit)
        } else {
            Ok(())
        };
    }
    let stroke =
        Keystroke::parse_with_os(key, OperatingSystem::Linux).map_err(|_| Refused::NotAKey)?;
    let held = stroke.modifiers.control || stroke.modifiers.alt || stroke.modifiers.platform;
    let function = stroke.key.len() > 1
        && stroke.key.starts_with('f')
        && stroke.key[1..].chars().all(|c| c.is_ascii_digit());
    // Keys that type nothing of their own may stand alone where they do not reach a terminal or a field.
    let bare = (name == "ExplorerDelete" && matches!(stroke.key.as_str(), "delete" | "backspace"))
        || (stroke.modifiers.shift && stroke.key == "insert")
        || (name.ends_with("ReasoningEffort") && stroke.modifiers.shift && stroke.key.len() > 1);
    if !held && !function && !bare {
        return Err(Refused::NeedsModifier);
    }
    if DIGITS.contains(&name) && !matches!(stroke.key.as_bytes(), [b'1'..=b'9']) {
        return Err(Refused::NeedsDigit);
    }
    Ok(())
}

/// Why a key is not one of an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refused {
    NotAKey,
    NeedsModifier,
    NeedsDigit,
}

/// What is wrong with the shortcuts that are chosen, if anything.
pub fn check_keys(chosen: &BTreeMap<String, Keys>) -> Result<(), String> {
    for (name, keys) in chosen {
        if shortcut(name).is_none() {
            return Err(trf(
                "keybindings: there is no action {}",
                &[&format!("{name:?}")],
            ));
        }
        for key in &keys.0 {
            // Of several strokes in a row, the first is the one that would be typed.
            for (at, stroke) in key.split_whitespace().enumerate() {
                let problem = match check_key(name, stroke) {
                    Err(Refused::NotAKey) => "keybindings.{}: {} is not a key",
                    Err(Refused::NeedsModifier) if at == 0 => {
                        "keybindings.{}: {} needs Ctrl, Alt or Super, as it would be typed otherwise"
                    }
                    Err(Refused::NeedsDigit) => "keybindings.{}: {} needs a number key from 1 to 9",
                    _ => continue,
                };
                return Err(trf(problem, &[name, &format!("{stroke:?}")]));
            }
        }
    }
    let mut taken: Vec<(Vec<String>, &str)> = Vec::new();
    for (name, key) in effective(chosen) {
        for strokes in strokes(name, key) {
            if taken
                .iter()
                .any(|(other, holder)| *other == strokes && meet(name, holder))
            {
                return Err(trf(
                    "keybindings: {} is bound twice, once to {}",
                    &[&format!("{key:?}"), name],
                ));
            }
            taken.push((strokes, name));
        }
    }
    Ok(())
}

/// The keys of a binding as they are on the caps of a keyboard.
pub(super) fn caps(name: &str, key: &str) -> Vec<String> {
    if let Some(tapped) = Tapped::of_key(key) {
        return vec![tapped.cap().to_owned(); 2];
    }
    let strokes = key
        .split_whitespace()
        .filter_map(|k| Keystroke::parse_with_os(k, OperatingSystem::Linux).ok());
    let mut caps = Vec::new();
    for stroke in strokes {
        let held = stroke.modifiers;
        for (on, cap) in [
            (held.platform, "Super"),
            (held.control, "Ctrl"),
            (held.alt, "Alt"),
            (held.shift, "\u{21e7}"),
        ] {
            if on {
                caps.push(cap.to_owned());
            }
        }
        caps.push(match stroke.key.as_str() {
            "left" => "\u{2190}".to_owned(),
            "right" => "\u{2192}".to_owned(),
            "up" => "\u{2191}".to_owned(),
            "down" => "\u{2193}".to_owned(),
            "pageup" => "PageUp".to_owned(),
            "pagedown" => "PageDown".to_owned(),
            "escape" => "Esc".to_owned(),
            "-" => "-".to_owned(),
            "1" if DIGITS.contains(&name) => "1–9".to_owned(),
            key => {
                let mut letters = key.chars();
                let first = letters.next().map(|c| c.to_ascii_uppercase());
                first.into_iter().chain(letters).collect()
            }
        });
    }
    caps
}

/// A binding in one text, as `Ctrl+⇧+T`.
pub(super) fn formatted(name: &str, key: &str) -> String {
    let between = if Tapped::of_key(key).is_some() {
        " "
    } else {
        "+"
    };
    caps(name, key).join(between)
}

/// The key that `action` is bound to now, as a text; empty when it has none.
pub(super) fn hint(action: &dyn Action, cx: &App) -> String {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let binding = keymap.bindings_for_action(action).next();
    binding.map_or_else(String::new, |binding| {
        let strokes: Vec<String> = binding
            .keystrokes()
            .iter()
            .map(|stroke| stroke.inner().unparse(OperatingSystem::Linux))
            .collect();
        formatted("", &strokes.join(" "))
    })
}

/// The actions of the window that a terminal does not take from them when it comes first: Orca's.
const IN_TERMINAL: [&str; 16] = [
    "SelectAllTerminal",
    "ClearTerminal",
    "EqualizePanes",
    "SetPaneTitle",
    "ClearPaneTitle",
    "CopySessionId",
    "NextPane",
    "PreviousPane",
    "ZoomPane",
    "PreviousRecentTab",
    "NextTerminalTab",
    "PreviousTerminalTab",
    "ToggleBoard",
    "ToggleDashboard",
    "ToggleChat",
    // What a terminal does itself; its search is for the program first.
    "CopyTerminalSelection",
];

/// The actions of the window that act on the pane of a terminal.
const IN_PANE: [&str; 7] = [
    "NextPane",
    "PreviousPane",
    "ZoomPane",
    "EqualizePanes",
    "SetPaneTitle",
    "ClearPaneTitle",
    "CopySessionId",
];

fn runs_in_terminal(name: &str) -> bool {
    name == "PasteIntoTerminal" || IN_TERMINAL.contains(&name)
}

/// What is said of an action about the keys of a terminal: a short word and what it means. Nothing is said of one
/// that works elsewhere only.
pub(super) fn terminal_status(
    name: &str,
    terminal_first: bool,
) -> Option<(&'static str, &'static str)> {
    let context = shortcut(name)?.context;
    let own = context == terminal_view::CONTEXT || IN_PANE.contains(&name);
    if context != CONTEXT && context != terminal_view::CONTEXT {
        return None;
    }
    Some(match (runs_in_terminal(name), own, terminal_first) {
        (true, true, _) => ("Terminal", "Runs from terminal panes."),
        (true, false, _) => (
            "Terminal active",
            "Still runs while a terminal has keyboard focus.",
        ),
        (false, _, false) => (
            "orcxide first",
            "Also runs while a terminal or TUI has keyboard focus.",
        ),
        (false, _, true) => (
            "Terminal first",
            "Disabled while a terminal or TUI has keyboard focus.",
        ),
    })
}

/// Bind the shortcuts of the window, in place of those that were bound before. `chosen` has been checked with
/// [`check_keys`].
pub fn bind_keys_with(cx: &mut App, chosen: &BTreeMap<String, Keys>, priority: ShortcutPriority) {
    let ours = bound_here();
    let terminal = KeyBindingContextPredicate::parse(terminal_view::CONTEXT).ok();
    let editor = KeyBindingContextPredicate::parse(EDITOR_INPUT).ok();
    let kept: Vec<KeyBinding> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|binding| {
            let action = binding.action().as_any().type_id();
            // A key that nothing takes in a terminal is ours too; elsewhere it is a component's.
            let silenced = action == TypeId::of::<NoAction>()
                && [terminal.as_ref(), editor.as_ref()].contains(&binding.predicate().as_deref());
            !ours.contains(&action) && !silenced
        })
        .cloned()
        .collect();
    cx.clear_key_bindings();
    cx.bind_keys(kept);
    let keys = effective(chosen);
    let mut bound: Vec<KeyBinding> = Vec::new();
    // The editor's own component searches on these: once they are taken off the action, they do nothing there.
    for (name, key) in [("FindInEditor", "ctrl-f"), ("ReplaceInEditor", "ctrl-h")] {
        if !keys_of(name, chosen).contains(&key) {
            bound.extend(load(key, Box::new(NoAction), EDITOR_INPUT, cx));
        }
    }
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
    if priority == ShortcutPriority::TerminalFirst {
        // Deeper than the window: the key is not an action there, so the program of the terminal gets it.
        for &(name, key) in &keys {
            let of_window = shortcut(name).is_some_and(|shortcut| {
                shortcut.context == CONTEXT || shortcut.context == terminal_view::CONTEXT
            });
            if of_window && !runs_in_terminal(name) {
                for binding in bindings(name, key, cx) {
                    let strokes: Vec<String> = binding
                        .keystrokes()
                        .iter()
                        .map(|stroke| stroke.inner().unparse(OperatingSystem::Linux))
                        .collect();
                    let none = Box::new(NoAction);
                    bound.extend(load(&strokes.join(" "), none, terminal_view::CONTEXT, cx));
                }
            }
        }
    }
    cx.bind_keys(bound);
}

/// The keys of lists and questions, which cannot be changed. Bound once.
pub fn bind_fixed_keys(cx: &mut App) {
    super::browser::bind_keys(cx);
    super::confirm::bind_keys(cx);
    super::quit::bind(cx);
    super::palette::bind_keys(cx);
    super::file_view::bind_notebook_keys(cx);
    operations::bind_keys(cx);
    file_view::bind_keys(cx);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{Keys, SHORTCUTS, bindings, caps, check_keys, effective};

    #[test]
    fn the_searches_share_their_keys_and_can_be_bound_elsewhere() {
        // One key, told apart by where it is pressed.
        check_keys(&chosen(&[])).expect("the usual keys");
        check_keys(&chosen(&[
            ("FindInEditor", "ctrl-alt-f"),
            ("FindInChat", "ctrl-f"),
        ]))
        .expect("chosen keys");
        check_keys(&chosen(&[
            ("FindInEditor", "ctrl-f"),
            ("ReplaceInEditor", "ctrl-f"),
        ]))
        .expect_err("twice in one place");
    }

    fn chosen(list: &[(&str, &str)]) -> BTreeMap<String, Keys> {
        list.iter()
            .map(|&(name, key)| {
                let keys = Some(key.to_owned()).filter(|key| !key.is_empty());
                (name.to_owned(), Keys(keys.into_iter().collect()))
            })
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
            ("NewTab", "ctrl-shift-d"),
            ("NewTab", "a"),
            ("NewTab", "ctrl-nothing-at-all-x"),
            ("Fly", "ctrl-alt-f"),
        ] {
            assert!(check_keys(&chosen(&[bad])).is_err(), "{bad:?}");
        }
        // The key of an action that is removed is free for another.
        let freed = chosen(&[("SplitRight", ""), ("NewTab", "ctrl-shift-d")]);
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
    fn each_agent_has_a_row_without_a_key(cx: &gpui_kit::TestAppContext) {
        let read: BTreeMap<String, Keys> =
            toml::from_str("NewAgentTab-claude = \"ctrl-alt-c\"").expect("read");
        assert_eq!(check_keys(&read), Ok(()));
        assert!(
            SHORTCUTS
                .iter()
                .any(|s| s.title == "New Claude tab" && s.usual.is_empty())
        );
        cx.update(|cx| {
            assert!(!bindings("NewAgentTab-claude", "ctrl-alt-c", cx).is_empty());
        });
    }

    #[gpui_kit::test]
    fn every_name_has_its_action(cx: &gpui_kit::TestAppContext) {
        cx.update(|cx| {
            for shortcut in SHORTCUTS.iter() {
                for key in shortcut.usual {
                    let name = shortcut.name;
                    assert!(!bindings(name, key, cx).is_empty(), "{name} {key}");
                }
            }
        });
    }

    #[test]
    fn several_keys_are_read_from_the_file_and_shown_as_caps() {
        let read: BTreeMap<String, Keys> = toml::from_str(
            "NewTab = [\"ctrl-alt-t\", \"ctrl-alt-n\"]\nShowTasks = \"\"\nSelectTab = \"ctrl-1\"",
        )
        .expect("read");
        assert_eq!(read["NewTab"].0, ["ctrl-alt-t", "ctrl-alt-n"]);
        assert_eq!(read["ShowTasks"].0, Vec::<String>::new());
        assert_eq!(check_keys(&read), Ok(()));
        assert_eq!(caps("NewTab", "ctrl-shift-]"), ["Ctrl", "\u{21e7}", "]"]);
        assert_eq!(caps("SelectTab", "alt-1"), ["Alt", "1–9"]);
        assert_eq!(
            caps("HistoryBack", "ctrl-alt-left"),
            ["Ctrl", "Alt", "\u{2190}"]
        );
        // A key of the list of files does not meet one of the terminal, but one of the window meets both.
        let apart = chosen(&[("ExplorerCopyPath", "ctrl-shift-c")]);
        assert_eq!(check_keys(&apart), Ok(()));
        assert!(check_keys(&chosen(&[("ExplorerCopyPath", "ctrl-shift-d")])).is_err());
    }
}
