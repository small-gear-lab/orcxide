//! What can be bound and is done with the mouse elsewhere: the worktree, the sidebar, the tabs and the changes.

use orcxide_core::{Scope, changed_files};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::*;

use super::listing::Filter;
use super::settings::Section;
use super::side::Side;
use super::{Overlay, Workbench};

/// What the list of worktrees adds to its key context.
const WORKTREE_LIST: &str = "WorktreeList";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(
        workbench,
        [
            AddReviewNote,
            AppZoomIn,
            AppZoomOut,
            AppZoomReset,
            CopyContext,
            FocusWorktreeList,
            MaximizeFloating,
            MinimizeFloating,
            NewAgentTab,
            NewBrowserSplitRight,
            NewBrowserTab,
            NewMarkdownTab,
            OpenMarkdownTab,
            RenameTab,
            ToggleFullScreen,
            ToggleStatusBar,
            MoveTabLeft,
            MoveTabRight,
            OpenPlugins,
            RenameWorktree,
            SearchSettings,
            SendReviewNotes,
            ShowChecks,
            ShowPorts,
            ToggleChangesView,
            ToggleChildWorkspaces,
            ToggleQuickCommands,
            ToggleSleeping
        ]
    );
}
pub(super) use keys::*;

impl Workbench {
    pub(super) fn on_keybound(root: Div, cx: &Context<Self>) -> Div {
        Self::on_app_actions(root, cx)
            .on_action(cx.listener(|this, _: &RenameWorktree, window, cx| {
                this.rename_worktree(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowChecks, window, cx| {
                this.toggle_side(Side::Checks, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowPorts, window, cx| {
                this.toggle_side(Side::Ports, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSleeping, _, cx| {
                this.arrange_window(|view| view.list.filters.toggle(Filter::HideSleeping), cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleChildWorkspaces, _, cx| {
                this.toggle_child_workspaces(cx);
            }))
            .on_action(cx.listener(|this, _: &FocusWorktreeList, window, cx| {
                this.sidebar.hidden = false;
                this.list_focus.focus(window, cx);
                cx.notify();
            }))
            .on_action(
                cx.listener(|this, _: &MoveTabLeft, window, cx| this.move_tab(-1, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &MoveTabRight, window, cx| this.move_tab(1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleQuickCommands, window, cx| {
                this.toggle_quick_menu(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenPlugins, window, cx| {
                this.open_settings_at(Section::Plugins, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SendReviewNotes, window, cx| {
                if this.open_changes(window, cx) {
                    this.send_notes(window, cx);
                }
            }))
    }

    /// The keys of the list of worktrees once it has the keyboard: arrows go through it, Enter and Escape leave it.
    pub(super) fn worktree_list_keys(
        &self,
        list: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        list.track_focus(&self.list_focus)
            .key_context(WORKTREE_LIST)
            .border_1()
            .border_color(transparent_black())
            .focus(|list| list.border_color(cx.theme().ring))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "up" => this.step_workspace(-1, window, cx),
                    "down" => this.step_workspace(1, window, cx),
                    "enter" | "escape" => {
                        this.focus_active(window, cx);
                        return cx.stop_propagation();
                    }
                    _ => return,
                }
                this.list_focus.focus(window, cx);
                cx.stop_propagation();
            }))
    }

    fn rename_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.workspace().path.clone() else {
            return;
        };
        if self.sidebar.repository_holding(&path).is_some() {
            self.sidebar.hidden = false;
            self.edit_details(path, window, cx);
        }
    }

    /// Move the shown tab of the focused group along its strip.
    fn move_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_groups();
        let Some(group) = self.workspace().groups.focused() else {
            return;
        };
        let at = group
            .shown
            .and_then(|item| Some((item, group.items.iter().position(|&i| i == item)?)));
        let Some((item, at)) = at else {
            return;
        };
        let to = at
            .checked_add_signed(step)
            .filter(|&to| to < group.items.len());
        if let Some(to) = to {
            self.move_item(item, group.id, to, window, cx);
        }
    }

    /// Show the changes of the file that is shown, or the file whose changes are shown.
    pub(super) fn toggle_changes_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay == Some(Overlay::Diff) {
            if let Some(path) = self.diff.chosen.clone() {
                self.open_change(&path, window, cx);
            }
            return;
        }
        let Some(directory) = self.workspace().path.clone() else {
            return;
        };
        let file = self.file().map(|file| file.path.clone());
        let relative = file.and_then(|file| {
            let relative = file.strip_prefix(&directory).ok()?;
            Some(relative.to_str()?.to_owned())
        });
        let Some(relative) = relative else {
            return;
        };
        // A file without changes stays as it is.
        let looking = cx.background_spawn(async move {
            let changed = changed_files(&directory, Scope::Uncommitted).unwrap_or_default();
            changed
                .iter()
                .any(|f| f.path == relative)
                .then_some(relative)
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = looking.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.open_changes(window, cx) {
                    this.diff.scope = Scope::Uncommitted;
                    this.show_file(path, window, cx);
                }
            });
        })
        .detach();
    }

    fn toggle_quick_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick.menu.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
            return;
        }
        let commands = self.quick_here();
        let workbench = cx.weak_entity();
        let menu = PopupMenu::build(window, cx, move |menu, _, _| {
            Self::quick_entries(&workbench, commands, menu)
        });
        let dismissed = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.quick.menu = None;
            // The form of a new command keeps the keyboard it was given.
            if this.quick.form.is_none() {
                this.focus_active(window, cx);
            }
            cx.notify();
        });
        menu.focus_handle(cx).focus(window, cx);
        self.quick.menu = Some((menu, dismissed));
        cx.notify();
    }

    /// The menu of the saved commands that a key opened, under the tab bar.
    pub(super) fn quick_menu(&self) -> Option<impl IntoElement + use<>> {
        let (menu, _) = self.quick.menu.as_ref()?;
        Some(deferred(
            div()
                .debug_selector(|| "quick-menu".to_owned())
                .absolute()
                .top(px(72.))
                .right(px(8.))
                .child(menu.clone()),
        ))
    }
}

#[cfg(test)]
mod tests;
