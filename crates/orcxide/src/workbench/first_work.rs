// When a workspace is named after its first request follows Orca (https://github.com/stablyai/orca), commit
// f1b336028:
//   src/main/agent-hooks/first-work/first-work-branch-rename.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Naming a workspace that was made without a name, once an agent in it got its first request.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, InteractiveElement as _, IntoElement,
    StatefulInteractiveElement as _, Styled as _, Window,
};
use orcxide_core::source_ai::ActionId;
use orcxide_core::{
    Details, Naming, branch_name_request, branch_slug, humanized, rename_along, rename_branch,
    renameable_branch,
};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::sidebar::small;
use crate::backend::Change;
use crate::i18n::tr;
use crate::said::first_request;

/// The request for a name: the built-in one, or the template of the settings with its places filled in.
fn filled(template: Option<&str>, first: &str) -> String {
    let base = branch_name_request(first);
    let Some(template) = template else {
        return base;
    };
    // Nothing of what the agent answered is read at this point, which Orca allows for too.
    template
        .replace("{assistantMessage}", "")
        .replace("{basePrompt}", &base)
        .replace("{firstPrompt}", first.trim())
}

/// Why a workspace could not be named after its first request.
pub(super) struct Unnamed {
    reason: String,
    /// What the agent reports to, to read the request from again.
    file: PathBuf,
    retrying: bool,
}

impl Workbench {
    /// What was said about the workspace at `path`, when it still waits to be named.
    fn unnamed(&self, path: &Path) -> Option<Details> {
        let projects = &self.sidebar.projects;
        let details = projects.iter().find_map(|p| p.details.get(path))?;
        (details.naming == Naming::FromFirstRequest).then(|| details.clone())
    }

    /// An agent began to work in the workspace at `path` and reports to `file`.
    pub(super) fn name_after_first_request(
        &mut self,
        path: PathBuf,
        file: &Path,
        window: &Window,
        cx: &Context<Self>,
    ) {
        if !self.ai.drafts.auto_rename_branch
            || self.unnamed(&path).is_none()
            || self.sidebar.naming.contains(&path)
        {
            return;
        }
        let Some(request) = first_request(file) else {
            return;
        };
        self.sidebar.naming.insert(path.clone());
        let repository = self.sidebar.repository_holding(&path);
        let writer = self.writer(ActionId::BranchName, repository.as_deref());
        // The template of the recipe, else that of `drafts.recipes`.
        let saved = self
            .ai
            .config
            .recipe(ActionId::BranchName, repository.as_deref())
            .template;
        let own = repository.and_then(|r| self.ai.drafts.repositories.get(&r));
        let template = saved
            .or_else(|| {
                own.into_iter()
                    .chain([&self.ai.drafts.recipes])
                    .find_map(|recipes| recipes.branch_name.clone())
            })
            .filter(|template| !template.trim().is_empty());
        // The other repositories of a task folder that are on the same branch take the same name.
        let companions: Vec<(PathBuf, String)> = self.task_folder(&path).map_or_default(|folder| {
            let others = folder.repositories().filter(|m| m.checkout != path);
            others
                .filter(|m| m.branch_created)
                .filter_map(|m| Some((m.checkout.clone(), m.branch.clone()?)))
                .collect()
        });
        let at = path.clone();
        let naming = cx.background_spawn(async move {
            // What was published or renamed since is left alone, and no model is asked for it.
            if renameable_branch(&at).map_err(|e| e.to_string())?.is_none() {
                return Ok(None);
            }
            let wanted = filled(template.as_deref(), &request);
            let answer = writer.ask(&at, &wanted)?;
            let slug = branch_slug(&answer);
            if slug.is_empty() {
                return Ok(None);
            }
            let old = renameable_branch(&at).map_err(|e| e.to_string())?;
            let renamed = rename_branch(&at, &slug).map_err(|e| e.to_string())?;
            if let (Some(old), Some(new)) = (&old, &renamed) {
                for (checkout, branch) in companions {
                    // One that switched, was published or has the name already keeps its own.
                    if branch == *old {
                        let _ = rename_along(&checkout, old, new);
                    }
                }
            }
            Ok(renamed)
        });
        let file = file.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let renamed: Result<Option<String>, String> = naming.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.named(path, file, renamed, window, cx);
            });
        })
        .detach();
    }

    fn named(
        &mut self,
        path: PathBuf,
        file: PathBuf,
        renamed: Result<Option<String>, String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let branch = match renamed {
            Ok(branch) => branch,
            Err(reason) => {
                // It is not tried again unless that is asked for.
                let failed = Unnamed {
                    reason,
                    file,
                    retrying: false,
                };
                self.sidebar.unnamed.insert(path, failed);
                return cx.notify();
            }
        };
        self.sidebar.unnamed.remove(&path);
        let Some(mut details) = self.unnamed(&path) else {
            return;
        };
        details.naming = Naming::Kept;
        if details.name.is_none() {
            details.name = branch.as_deref().map(humanized);
        }
        let change = Change::Details { path, details };
        self.change(change, window, cx, |_, _, _, _| {});
    }
}

impl Workbench {
    /// The mark of a row whose workspace could not be named: pressing it says why.
    pub(super) fn unnamed_mark(
        &self,
        id: usize,
        path: &Path,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let failed = self.sidebar.unnamed.get(path)?;
        let (icon, said) = if failed.retrying {
            (
                IconName::LoaderCircle,
                tr("Naming this workspace…").to_owned(),
            )
        } else {
            let said = format!("{}\n{}", tr("Couldn’t auto-name"), failed.reason);
            (IconName::CircleAlert, said)
        };
        let asked = path.to_owned();
        let mark = small(("unnamed", id), icon)
            .debug_selector(move || format!("unnamed-{id}"))
            .text_color(cx.theme().muted_foreground)
            .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.show_unnamed(asked.clone(), window, cx);
            }));
        Some(mark)
    }

    fn show_unnamed(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(failed) = self.sidebar.unnamed.get(&path).filter(|f| !f.retrying) else {
            return;
        };
        let reason = failed.reason.clone();
        let copied = reason.clone();
        let copy = Choice::new("unnamed-copy", "Copy error", false, move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
        });
        let dismiss = Choice::new("unnamed-dismiss", "Dismiss", false, {
            let path = path.clone();
            move |this, _, cx| {
                this.sidebar.unnamed.remove(&path);
                cx.notify();
            }
        });
        let again = Choice::new(
            "unnamed-retry",
            "Try again",
            false,
            move |this, window, cx| {
                this.retry_naming(&path, window, cx);
            },
        );
        let title = tr("Couldn’t auto-name").to_owned();
        let lines = vec![
            Line::Heading(tr("Error details").to_owned()),
            Line::Text(reason),
        ];
        let ticket = self.next_id();
        let choices = vec![copy, dismiss, again];
        let asked = Confirmation::new(title, lines, choices, ticket, cx).cancel_named("Close");
        self.ask_confirmation(asked, window, cx);
    }

    fn retry_naming(&mut self, path: &Path, window: &Window, cx: &mut Context<Self>) {
        let Some(failed) = self.sidebar.unnamed.get_mut(path) else {
            return;
        };
        failed.retrying = true;
        let file = failed.file.clone();
        self.sidebar.naming.remove(path);
        self.name_after_first_request(path.to_owned(), &file, window, cx);
        // Nothing was asked for, as when it was named in the meantime: the mark is done with.
        if !self.sidebar.naming.contains(path) {
            self.sidebar.unnamed.remove(path);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{branch_name_request, filled};

    #[test]
    fn a_template_of_the_name_of_a_branch_is_filled_in() {
        let base = branch_name_request("Fix the login");
        assert_eq!(filled(None, "Fix the login"), base);
        assert_eq!(
            filled(
                Some("{basePrompt}\nShort: {firstPrompt}{assistantMessage}"),
                " Fix the login "
            ),
            format!("{base}\nShort: Fix the login")
        );
    }
}
