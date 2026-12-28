// Naming an untitled file when it is saved is ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/editor/panel/untitled-rename/UntitledFileRenameDialog.tsx
//   src/renderer/src/components/editor/panel/untitled-rename/useUntitledFileRename.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A file of "New Markdown" has no name of its own yet: saving it asks for one and for a folder.

use std::path::{Component, Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::operations;

use super::FileView;
use crate::i18n::tr;
use crate::layout::Id;
use crate::workbench::Workbench;

pub(super) struct SaveAs {
    name: Entity<InputState>,
    folder: Entity<InputState>,
    /// What the name keeps after what is typed, with its dot.
    extension: String,
    /// The top of the workspace, outside which the file cannot go.
    root: PathBuf,
    /// What is wrong, and the name and folder it was said of.
    error: Option<(&'static str, [SharedString; 2])>,
    _events: [Subscription; 2],
}

/// Where the file goes in the workspace at `root`, from what was typed, or what is wrong with it.
fn destination(
    root: &Path,
    name: &str,
    folder: &str,
    extension: &str,
) -> Result<PathBuf, &'static str> {
    let typed = name.trim();
    let stem = typed
        .strip_suffix(extension)
        .filter(|_| !extension.is_empty())
        .unwrap_or(typed);
    if stem.is_empty() {
        return Err("Name cannot be empty");
    }
    if stem.contains(['/', '\\']) {
        return Err("Name cannot contain path separators");
    }
    let folder = folder.trim().trim_end_matches('/');
    if folder.is_empty() {
        return Err("Folder path cannot be empty");
    }
    let outside = "Folder must be inside the current workspace";
    let relative = Path::new(folder).strip_prefix(root).map_err(|_| outside)?;
    if relative
        .components()
        .any(|part| part == Component::ParentDir)
    {
        return Err(outside);
    }
    Ok(relative.join(format!("{stem}{extension}")))
}

impl Workbench {
    /// Ask for the name and the folder of the untitled file of the tab.
    pub(super) fn ask_name(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.markdown_root(cx);
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        let Some(root) = root.or_else(|| file.path.parent().map(Path::to_path_buf)) else {
            return;
        };
        let part = |part: Option<&std::ffi::OsStr>| {
            part.unwrap_or_default().to_string_lossy().into_owned()
        };
        let stem = part(file.path.file_stem());
        let extension = file
            .path
            .extension()
            .map_or_else(String::new, |end| format!(".{}", end.to_string_lossy()));
        let at = root.display().to_string();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("file name"))
                .default_value(stem.clone())
        });
        let folder = cx.new(|cx| InputState::new(window, cx).default_value(at));
        let events = [&name, &folder].map(|input| {
            cx.subscribe_in(input, window, move |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_as(id, window, cx);
                } else if matches!(event, InputEvent::Change) {
                    this.forget_said(id, cx);
                }
            })
        });
        name.update(cx, |name, cx| {
            name.set_selected_range(0..stem.len(), cx);
            name.focus(window, cx);
        });
        file.save_as = Some(Box::new(SaveAs {
            name,
            folder,
            extension,
            root,
            error: None,
            _events: events,
        }));
        cx.notify();
    }

    fn say_of_name(&mut self, id: Id, error: &'static str, cx: &mut Context<Self>) {
        let file = self.files.iter_mut().find(|file| file.id == id);
        if let Some(asked) = file.and_then(|file| file.save_as.as_mut()) {
            let typed = [asked.name.read(cx).value(), asked.folder.read(cx).value()];
            asked.error = Some((error, typed));
            cx.notify();
        }
    }

    /// What was said of a name or a folder goes when either is changed.
    fn forget_said(&mut self, id: Id, cx: &mut Context<Self>) {
        let file = self.files.iter_mut().find(|file| file.id == id);
        if let Some(asked) = file.and_then(|file| file.save_as.as_mut()) {
            let typed = [asked.name.read(cx).value(), asked.folder.read(cx).value()];
            if asked.error.as_ref().is_some_and(|(_, said)| *said != typed) {
                asked.error = None;
                cx.notify();
            }
        }
    }

    fn drop_save_as(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
            file.save_as = None;
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// Save the untitled file under the name that was typed. Nothing that is there is written over.
    fn save_as(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let Some(asked) = &file.save_as else {
            return;
        };
        let (name, folder) = (asked.name.read(cx).value(), asked.folder.read(cx).value());
        let root = asked.root.clone();
        let to = match destination(&root, &name, &folder, &asked.extension) {
            Ok(to) => to,
            Err(error) => return self.say_of_name(id, error, cx),
        };
        let old = file.path.clone();
        let Ok(from) = old.strip_prefix(&root).map(Path::to_path_buf) else {
            return self.say_of_name(id, "Failed to save file", cx);
        };
        let moves = to != from;
        if moves && root.join(&to).symlink_metadata().is_ok() {
            return self.say_of_name(id, "A file with that name already exists", cx);
        }
        if file.unsaved(cx) && !self.write_file(id, window, cx) {
            return self.say_of_name(id, "Failed to save file", cx);
        }
        if moves {
            let (from, to) = (from.display().to_string(), to.display().to_string());
            let folder = root.join(&to);
            let renamed = folder
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| operations::rename(&root, &from, &to));
            if let Err(error) = renamed {
                self.sidebar.report(error.to_string());
                return self.say_of_name(id, "Failed to save file", cx);
            }
            self.follow_files(&root, &from, &to);
        }
        if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
            file.untitled = false;
        }
        self.drop_save_as(id, window, cx);
        self.keep_drafts(cx);
        self.remember();
        self.read_tree(window, cx).detach();
        self.format_file(id, window, cx);
    }

    /// Let the user pick the folder in the dialog of the system.
    fn browse_for_folder(id: Id, window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.first().map(|path| path.display().to_string()) else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let file = this.files.iter().find(|file| file.id == id);
                if let Some(asked) = file.and_then(|file| file.save_as.as_ref()) {
                    let folder = asked.folder.clone();
                    folder.update(cx, |folder, cx| folder.set_value(path, window, cx));
                    this.forget_said(id, cx);
                }
            });
        })
        .detach();
    }

    /// The question, over the tab of the file.
    pub(super) fn save_as_dialog(file: &FileView, cx: &Context<Self>) -> Option<Div> {
        let asked = file.save_as.as_ref()?;
        let id = file.id;
        let theme = cx.theme();
        let label = |text: &'static str| {
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let row = || div().flex().items_center().gap_2();
        let field = |input: &Entity<InputState>| div().flex_1().min_w_0().child(Input::new(input));
        let browse = Button::new("save-as-browse")
            .outline()
            .small()
            .icon(IconName::FolderOpen)
            .tooltip(tr("Browse folders"))
            .on_click(cx.listener(move |_, _, window, cx| {
                Self::browse_for_folder(id, window, cx);
            }));
        let card = div()
            .debug_selector(|| "save-as".to_owned())
            .w(px(340.))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("Save as")))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(tr("Name your file and pick a folder.")),
            )
            .child(label(tr("Name")))
            .child(
                row()
                    .child(field(&asked.name))
                    .child(div().text_xs().child(asked.extension.clone())),
            )
            .child(label(tr("Folder")))
            .child(row().child(field(&asked.folder)).child(browse))
            .children(asked.error.as_ref().map(|&(error, _)| {
                div()
                    .debug_selector(|| "save-as-error".to_owned())
                    .text_xs()
                    .text_color(theme.danger)
                    .child(tr(error))
            }))
            .child(
                row()
                    .justify_end()
                    .child(
                        Button::new("save-as-cancel")
                            .debug_selector(|| "save-as-cancel".to_owned())
                            .outline()
                            .small()
                            .label(tr("Cancel"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.drop_save_as(id, window, cx);
                            })),
                    )
                    .child(
                        Button::new("save-as-save")
                            .debug_selector(|| "save-as-save".to_owned())
                            .primary()
                            .small()
                            .label(tr("Save"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save_as(id, window, cx);
                            })),
                    ),
            );
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .flex()
                .justify_center()
                .items_center()
                .bg(theme.background.opacity(0.6))
                .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.drop_save_as(id, window, cx);
                    }
                }))
                .child(card),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::destination;

    #[test]
    fn a_name_and_a_folder_make_a_path_inside_the_workspace() {
        let to = |name, folder| destination(Path::new("/w"), name, folder, ".md");
        assert_eq!(to(" notes ", "/w/"), Ok(PathBuf::from("notes.md")));
        assert_eq!(to("notes.md", "/w/a/b"), Ok(PathBuf::from("a/b/notes.md")));
        assert!(to(".md", "/w").is_err());
        assert!(to("a/b", "/w").is_err());
        assert!(to("a", "  ").is_err());
        assert!(to("a", "/x").is_err());
        assert!(to("a", "/w/../x").is_err());
    }
}
