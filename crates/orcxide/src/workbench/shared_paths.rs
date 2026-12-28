// "Worktree shared paths" of a project and its words follow Orca (https://github.com/stablyai/orca), commit
// ac959917b:
//   src/renderer/src/components/settings/repository/worktrees/WorktreeSymlinksSection.tsx
//   src/renderer/src/lib/directory-input/directory-path-suggestion-filter.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The paths of a project that its new worktrees link to, in the settings of the project.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::Project;

use super::Workbench;
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// The most suggestions that are listed.
const MOST: usize = 50;

pub(super) struct SharedPaths {
    repository: PathBuf,
    input: Entity<InputState>,
    /// "Add path" was pressed.
    adding: bool,
    /// What is at the top of the primary checkout, and whether each is a directory.
    entries: Vec<(String, bool)>,
    _events: Subscription,
}

impl SharedPaths {
    pub(super) fn new(repository: &Path, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("Type a path (e.g. .env or node_modules)…"))
        });
        let events = cx.subscribe_in(
            &input,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    let typed = input.read(cx).value().to_string();
                    this.share_path(&typed, window, cx);
                }
                _ => {}
            },
        );
        Self {
            repository: repository.to_owned(),
            input,
            adding: false,
            entries: Vec::new(),
            _events: events,
        }
    }
}

/// The entries of `repository`, the directories first.
fn entries_of(repository: &Path) -> Vec<(String, bool)> {
    let listed = std::fs::read_dir(repository)
        .into_iter()
        .flatten()
        .flatten();
    let mut entries: Vec<(String, bool)> = listed
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let directory = std::fs::metadata(entry.path()).is_ok_and(|m| m.is_dir());
            (name != ".git").then_some((name, directory))
        })
        .collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    entries
}

/// The path that `typed` names, if it is a new one.
fn added(typed: &str, paths: &[String]) -> Option<String> {
    let path = typed.trim().trim_start_matches('/');
    let new = !path.is_empty() && !paths.iter().any(|have| have == path);
    new.then(|| path.to_owned())
}

impl Workbench {
    /// Save what `change` makes of the shared paths of the project whose settings are open, at once.
    fn store_shared(
        &mut self,
        change: impl FnOnce(&mut Vec<String>),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = &self.project_form else {
            return;
        };
        let repository = form.shared.repository.clone();
        let Some(project) = self.project_at(&repository) else {
            return;
        };
        let mut settings = project.repository.settings.clone();
        change(&mut settings.shared_paths);
        let change = Change::Configure {
            repository,
            name: project.repository.name.clone(),
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    fn share_path(&mut self, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.project_form else {
            return;
        };
        let input = form.shared.input.clone();
        let paths = self
            .project_at(&form.shared.repository)
            .map_or(&[][..], |p| &p.repository.settings.shared_paths);
        let path = added(typed, paths);
        input.update(cx, |input, cx| input.set_value("", window, cx));
        if let Some(path) = path {
            if let Some(form) = &mut self.project_form {
                form.shared.adding = false;
            }
            self.store_shared(|paths| paths.push(path), window, cx);
        }
        cx.notify();
    }

    pub(super) fn shared_section(
        shared: &SharedPaths,
        project: &Project,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let paths = &project.repository.settings.shared_paths;
        let add = Button::new("shared-add")
            .outline()
            .small()
            .icon(IconName::Plus)
            .label(tr("Add path"))
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(form) = &mut this.project_form {
                    form.shared.adding = !form.shared.adding;
                    if form.shared.adding {
                        form.shared.entries = entries_of(&form.shared.repository);
                        let input = form.shared.input.clone();
                        input.update(cx, |input, cx| input.focus(window, cx));
                    }
                    cx.notify();
                }
            }));
        let heading = div()
            .flex()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Worktree shared paths")),
                    )
                    .child(div().text_color(muted).child(tr(
                        "On macOS, new worktrees copy these paths using APFS clones when possible. Otherwise, they link to the primary checkout.",
                    ))),
            )
            .child(div().debug_selector(|| "shared-add".to_owned()).child(add));
        let count = if paths.len() == 1 {
            tr("1 path").to_owned()
        } else {
            trf("{} paths", &[&paths.len().to_string()])
        };
        let linked = paths.iter().enumerate().map(|(at, path)| {
            let removed = path.clone();
            let remove = Button::new(("shared-remove", at))
                .ghost()
                .xsmall()
                .icon(IconName::X)
                .tooltip(trf("Remove {}", &[path]))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let removed = removed.clone();
                    this.store_shared(|paths| paths.retain(|p| *p != removed), window, cx);
                }));
            div()
                .flex()
                .items_center()
                .gap_1()
                .pl_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(path.clone())
                .child(
                    div()
                        .debug_selector(move || format!("shared-remove-{at}"))
                        .child(remove),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(heading)
            .children(
                shared
                    .adding
                    .then(|| Self::shared_suggestions(shared, paths, cx)),
            )
            .children(paths.is_empty().then(|| {
                div()
                    .text_color(muted)
                    .child(tr("No shared paths configured for this repository."))
            }))
            .children((!paths.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(tr("Linked paths"))
                            .child(div().text_color(muted).child(count)),
                    )
                    .child(div().flex().flex_wrap().gap_1().children(linked))
            }))
    }

    fn shared_suggestions(shared: &SharedPaths, paths: &[String], cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let typed = shared.input.read(cx).value();
        let typed = typed.trim().trim_start_matches('/').to_owned();
        let sought = typed.to_lowercase();
        let matching: Vec<&(String, bool)> = shared
            .entries
            .iter()
            .filter(|(name, _)| name.to_lowercase().contains(&sought))
            .take(MOST)
            .collect();
        let exact = matching.iter().any(|(name, _)| *name == typed);
        let literal = !typed.is_empty() && !exact && !paths.contains(&typed);
        let row = |id: ElementId, path: String, said: String, cx: &Context<Self>| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .gap_2()
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().secondary))
                .child(said)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.share_path(&path, window, cx);
                }))
        };
        let literal = literal.then(|| {
            row(
                "shared-literal".into(),
                typed.clone(),
                trf("Add {}", &[&typed]),
                cx,
            )
            .debug_selector(|| "shared-literal".to_owned())
        });
        let none = matching.is_empty() && literal.is_none();
        let suggestions = matching
            .into_iter()
            .enumerate()
            .map(|(at, (name, directory))| {
                let said = if *directory {
                    format!("{name}/")
                } else {
                    name.clone()
                };
                let have = paths.contains(name);
                row(("shared-entry", at).into(), name.clone(), said, cx)
                    .debug_selector(move || format!("shared-entry-{at}"))
                    .children(have.then(|| div().text_color(muted).child(tr("added"))))
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Input::new(&shared.input))
            .child(
                div()
                    .id("shared-suggestions")
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(literal)
                    .children(suggestions),
            )
            .children(none.then(|| {
                div()
                    .text_color(muted)
                    .child(tr("No matches. Keep typing to add a custom path."))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::added;

    #[test]
    fn a_path_is_taken_once_without_the_slash_before_it() {
        let have = vec![".env".to_owned()];
        assert_eq!(
            added(" /node_modules ", &have),
            Some("node_modules".to_owned())
        );
        assert_eq!(added("/.env", &have), None);
        assert_eq!(added(" / ", &have), None);
    }
}
