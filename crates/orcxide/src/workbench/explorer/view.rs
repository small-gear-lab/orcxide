// What the toolbar of the explorer does, what is hidden, and narrowing by name follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/right-sidebar/file-explorer/panel/FileExplorerToolbar.tsx
//   src/renderer/src/components/right-sidebar/file-explorer/panel/use-file-explorer-name-filter.ts
//   src/renderer/src/components/right-sidebar/file-explorer/content-search/file-search-include-pattern.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What of the files the explorer shows, and the buttons above them.

use std::collections::HashSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{ROWS, Row, Workbench, compact};
use crate::i18n::tr;

/// What is chosen not to be seen, and how folders are listed.
#[derive(Debug, Clone, Copy)]
pub(super) struct View {
    hide_dotfiles: bool,
    hide_ignored: bool,
    pub(super) compact_folders: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            hide_dotfiles: false,
            hide_ignored: false,
            compact_folders: compact::kept(compact::file().as_deref()),
        }
    }
}

impl View {
    pub(super) fn shows(self, path: &str, ignored: &HashSet<String>) -> bool {
        let dotted = || path.split('/').any(|part| part.starts_with('.'));
        !(self.hide_ignored && ignored.contains(path) || self.hide_dotfiles && dotted())
    }
}

/// The field that narrows the files by name.
pub(super) struct Filter {
    pub(super) query: String,
    input: Entity<InputState>,
    _events: Subscription,
}

/// The ignored files, and the directories in which there is nothing else.
pub(super) fn faded(listed: &[String], ignored: &HashSet<String>) -> HashSet<String> {
    fn above(path: &str) -> impl Iterator<Item = &str> {
        path.match_indices('/').map(|(at, _)| &path[..at])
    }
    let kept: HashSet<&str> = listed.iter().flat_map(|path| above(path)).collect();
    let mut faded = ignored.clone();
    faded.extend(
        ignored
            .iter()
            .flat_map(|path| above(path))
            .filter(|directory| !kept.contains(directory))
            .map(str::to_owned),
    );
    faded
}

/// The files whose path holds `query`, whatever the case, those whose name does first.
pub(super) fn matches(paths: &[&String], query: &str) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<(bool, &str)> = paths
        .iter()
        .filter(|path| !path.ends_with('/'))
        .filter_map(|path| {
            let lower = path.to_lowercase();
            let name = lower.rsplit('/').next().unwrap_or_default();
            lower
                .contains(&query)
                .then(|| (!name.contains(&query), path.as_str()))
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    found.truncate(ROWS);
    let row = |(_, path): (bool, &str)| Row {
        depth: 0,
        name: path.to_owned(),
        path: path.to_owned(),
        directory: false,
        chain: Vec::new(),
    };
    found.into_iter().map(row).collect()
}

/// The pattern to include what is in the folder of `path`, and nothing of a folder of the same name elsewhere.
pub(super) fn folder_glob(path: &str) -> String {
    let mut glob = String::new();
    for c in path.chars() {
        if "\\*?[]{}!,".contains(c) {
            glob.push('\\');
        }
        glob.push(c);
    }
    format!("./{glob}/**")
}

fn button(id: &'static str, name: &'static str, icon: IconName, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex_none()
        .cursor_pointer()
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(icon).size_3p5())
        .tooltip(move |window, cx| Tooltip::new(tr(name)).build(window, cx))
}

impl Workbench {
    pub(super) fn filter_button(cx: &Context<Self>) -> Stateful<Div> {
        button("filter-files", "Filter files by name", IconName::Search, cx).on_click(cx.listener(
            |this, _, window, cx| {
                this.toggle_name_filter(window, cx);
            },
        ))
    }

    pub(super) fn collapse_button(cx: &Context<Self>) -> Stateful<Div> {
        button("collapse-all", "Collapse All", IconName::ListCollapse, cx).on_click(cx.listener(
            |this, _, _, cx| {
                this.explorer.open.clear();
                cx.notify();
            },
        ))
    }

    fn toggle_name_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.explorer.filter.take().is_some() {
            self.focus_explorer(window, cx);
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter files…")));
        let events = cx.subscribe(&input, |this, input, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(filter) = &mut this.explorer.filter
            {
                filter.query = input.read(cx).value().to_string();
                cx.notify();
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.explorer.filter = Some(Filter {
            query: String::new(),
            input,
            _events: events,
        });
        cx.notify();
    }

    /// Go to the field that filters the files by name, opening it if need be. `typed` is what it starts with;
    /// without it, what is in it is selected.
    pub(super) fn find_by_name(
        &mut self,
        typed: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.explorer.filter.is_none() {
            self.toggle_name_filter(window, cx);
        }
        let Some(filter) = &mut self.explorer.filter else {
            return;
        };
        let input = filter.input.clone();
        if let Some(typed) = &typed {
            filter.query.clone_from(typed);
        }
        input.update(cx, |input, cx| {
            if let Some(typed) = typed {
                let end = typed.len();
                input.set_value(typed, window, cx);
                input.set_selected_range(end..end, cx);
            } else {
                let end = input.value().len();
                input.set_selected_range(0..end, cx);
            }
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn filter_field(&self, cx: &Context<Self>) -> Option<Div> {
        let filter = self.explorer.filter.as_ref()?;
        Some(
            div()
                .flex_none()
                .px_2()
                .pb_1()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    let stroke = &event.keystroke;
                    if stroke.key == "escape" {
                        cx.stop_propagation();
                        this.toggle_name_filter(window, cx);
                    } else if stroke.key == "f" && stroke.modifiers.control {
                        cx.stop_propagation();
                        this.find_by_name(None, window, cx);
                    }
                }))
                .child(Input::new(&filter.input)),
        )
    }

    /// What is left out: dotfiles by what was chosen for the workspace, ignored files by the setting.
    pub(in crate::workbench) fn follow_explorer_view(&mut self) {
        let hidden = &self.kept.view.dotfiles_hidden;
        self.explorer.view.hide_dotfiles = hidden.contains(&self.explorer.root);
        self.explorer.view.hide_ignored = self.prefs.hide_ignored;
    }

    pub(super) fn toggle_dotfiles(&mut self, cx: &mut Context<Self>) {
        let root = self.explorer.root.clone();
        let hide = !self.explorer.view.hide_dotfiles;
        self.arrange_window(
            |view| {
                if hide {
                    view.dotfiles_hidden.insert(root);
                } else {
                    view.dotfiles_hidden.remove(&root);
                }
            },
            cx,
        );
        self.follow_explorer_view();
        cx.notify();
    }

    fn toggle_compact_folders(&mut self, cx: &mut Context<Self>) {
        let on = !self.explorer.view.compact_folders;
        self.explorer.view.compact_folders = on;
        compact::keep(compact::file().as_deref(), on);
        cx.notify();
    }

    fn toggle_ignored(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prefs.hide_ignored = !self.prefs.hide_ignored;
        self.follow_explorer_view();
        let shown = !self.prefs.hide_ignored;
        self.keep_setting("files.show_ignored", shown.into(), window, cx);
        cx.notify();
    }

    pub(super) fn more_button(cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        Button::new("explorer-more")
            .debug_selector(|| "explorer-more".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::Ellipsis)
            .tooltip(tr("More Explorer Actions"))
            .dropdown_menu(move |menu, _, cx| Self::view_menu(&workbench, menu, cx))
    }

    fn view_menu(workbench: &WeakEntity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let view = this.read(cx).explorer.view;
        let (dotfiles, ignored) = (workbench.clone(), workbench.clone());
        let compacted = workbench.clone();
        menu.item(
            PopupMenuItem::new(tr("Compact Folders"))
                .checked(view.compact_folders)
                .on_click(move |_, _, cx| {
                    let _ = compacted.update(cx, Self::toggle_compact_folders);
                }),
        )
        .item(
            PopupMenuItem::new(tr("Show Dotfiles"))
                .checked(!view.hide_dotfiles)
                .on_click(move |_, _, cx| {
                    let _ = dotfiles.update(cx, Self::toggle_dotfiles);
                }),
        )
        .item(
            PopupMenuItem::new(tr("Show Git Ignored Files"))
                .checked(!view.hide_ignored)
                .on_click(move |_, window, cx| {
                    let _ = ignored.update(cx, |this, cx| this.toggle_ignored(window, cx));
                }),
        )
        .map(|menu| Self::open_workspace_in(workbench, menu, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{HashSet, View, faded, folder_glob, matches};

    #[test]
    fn what_is_hidden_faded_and_found_by_name() {
        let listed = ["a/kept", ".env"].map(str::to_owned);
        let ignored: HashSet<String> = ["a/log", "out/b/c"].map(str::to_owned).into();
        let mut shown: Vec<String> = faded(&listed, &ignored).into_iter().collect();
        shown.sort_unstable();
        assert_eq!(shown, ["a/log", "out", "out/b", "out/b/c"]);
        let view = View {
            hide_dotfiles: true,
            hide_ignored: true,
            compact_folders: true,
        };
        assert!(view.shows("a/kept", &ignored));
        assert!(!view.shows("a/log", &ignored));
        assert!(!view.shows("x/.git/y", &ignored));
        let paths = ["main/other", "src/Main.rs", "src/lib.rs"].map(str::to_owned);
        let paths: Vec<&String> = paths.iter().collect();
        let found: Vec<String> = matches(&paths, " main ")
            .into_iter()
            .map(|r| r.path)
            .collect();
        assert_eq!(found, ["src/Main.rs", "main/other"]);
        assert_eq!(folder_glob("a/[id]"), "./a/\\[id\\]/**");
    }
}
