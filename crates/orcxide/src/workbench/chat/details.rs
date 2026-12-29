// The row of the machine, folder and branch under the message box follows Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/native-chat/composer/controls/NativeChatComposerWorkspace.tsx
//   src/renderer/src/components/native-chat/composer/controls/native-chat-composer-workspace.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Where the agent of a chat works, under the field of the chat.

use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _};
use gpui_kit::*;

use super::Chat;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::listing::name_of;

/// The folder and the branch of the worktree that holds `directory`.
struct Place {
    folder: String,
    branch: Option<String>,
}

impl Workbench {
    fn chat_folder_of(&self, directory: &Path) -> Place {
        let found = self
            .sidebar
            .projects
            .iter()
            .flat_map(|project| project.worktrees.iter().map(move |w| (project, w)))
            .filter(|(_, worktree)| directory.starts_with(&worktree.path))
            // A worktree inside another one is the nearer.
            .max_by_key(|(_, worktree)| worktree.path.as_os_str().len());
        let Some((project, worktree)) = found else {
            return Place {
                folder: folder_of(directory),
                branch: None,
            };
        };
        let branch = worktree
            .branch
            .as_deref()
            .map(|branch| branch.trim_start_matches("refs/heads/").to_owned());
        let shown = name_of(project, worktree);
        // A name that only repeats the branch says nothing: the repository does.
        let folder = if branch.as_ref() == Some(&shown) && shown != project.repository.name {
            project.repository.name.clone()
        } else {
            shown
        };
        Place { folder, branch }
    }

    /// The row, when the settings ask for it.
    pub(super) fn chat_place(&self, chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        if !self.prefs.chat.show_folder_and_branch {
            return None;
        }
        let host = chat
            .host
            .as_ref()
            .and_then(|_| self.tab()?.host.as_ref())
            .map(|place| (place.host.clone(), place.directory.clone()));
        let (machine, place, path) = if let Some((host, directory)) = host {
            let directory = directory.unwrap_or_default();
            let branch = self
                .hosts
                .listed
                .iter()
                .filter(|(remote, _)| remote.host == host)
                .filter_map(|(_, listed)| listed.as_ref().ok())
                .flatten()
                .find(|worktree| worktree.path == directory)
                .and_then(|worktree| worktree.branch.clone());
            let folder = folder_of(&directory);
            (host, Place { folder, branch }, directory)
        } else {
            let directory = chat.composer.directory()?.to_path_buf();
            let place = self.chat_folder_of(&directory);
            (self.prefs.computer.clone(), place, directory)
        };
        let text = |text: String| div().min_w_0().truncate().child(text);
        let path = path.display().to_string();
        Some(
            div()
                .debug_selector(|| "chat-place".to_owned())
                .flex()
                .items_center()
                .gap_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text(machine))
                .child(
                    div()
                        .id("chat-place-folder")
                        .min_w_0()
                        .truncate()
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(path.clone())
                                .build(window, cx)
                        })
                        .child(place.folder),
                )
                .children(place.branch.map(|branch| {
                    let copied = branch.clone();
                    Button::new("chat-place-branch")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Copy)
                        .label(branch.clone())
                        .tooltip(trf("Copy {}", &[&branch]))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        }))
                })),
        )
    }
}

fn folder_of(directory: &Path) -> String {
    directory.file_name().map_or_else(
        || tr("Home").to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}
