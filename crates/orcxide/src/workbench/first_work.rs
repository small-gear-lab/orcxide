// When a workspace is named after its first request follows Orca (https://github.com/stablyai/orca), commit
// f1b336028:
//   src/main/agent-hooks/first-work/first-work-branch-rename.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Naming a workspace that was made without a name, once an agent in it got its first request.

use std::path::{Path, PathBuf};

use gpui_kit::{AppContext as _, Context, Window};
use orcxide_core::{
    Details, Naming, branch_name_request, branch_slug, humanized, rename_branch, renameable_branch,
};

use super::Workbench;
use super::draft::ask;
use crate::backend::Change;
use crate::i18n::trf;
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

impl Workbench {
    /// Note that the workspace just made at `path` waits to be named.
    pub(super) fn await_first_request(
        &mut self,
        path: PathBuf,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // It is new: there is nothing else that was said about it.
        let details = Details {
            naming: Naming::FromFirstRequest,
            ..Details::default()
        };
        let change = Change::Details { path, details };
        self.change(change, window, cx, |_, _, _, _| {});
    }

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
        if !self.drafts.auto_rename_branch
            || self.unnamed(&path).is_none()
            || self.sidebar.naming.contains(&path)
        {
            return;
        }
        let Some(request) = first_request(file) else {
            return;
        };
        self.sidebar.naming.insert(path.clone());
        let command = self.draft_command();
        let own = self
            .sidebar
            .repository_holding(&path)
            .and_then(|r| self.drafts.repositories.get(&r));
        let template = own
            .into_iter()
            .chain([&self.drafts.recipes])
            .find_map(|recipes| recipes.branch_name.clone())
            .filter(|template| !template.trim().is_empty());
        let at = path.clone();
        let naming = cx.background_spawn(async move {
            // What was published or renamed since is left alone, and no model is asked for it.
            if renameable_branch(&at).map_err(|e| e.to_string())?.is_none() {
                return Ok(None);
            }
            let wanted = filled(template.as_deref(), &request);
            let answer = ask(&command, &at, &wanted)?;
            let slug = branch_slug(&answer);
            if slug.is_empty() {
                return Ok(None);
            }
            rename_branch(&at, &slug).map_err(|e| e.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let renamed: Result<Option<String>, String> = naming.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.named(path, renamed, window, cx);
            });
        })
        .detach();
    }

    fn named(
        &mut self,
        path: PathBuf,
        renamed: Result<Option<String>, String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let branch = match renamed {
            Ok(branch) => branch,
            Err(problem) => {
                // It is not tried again while the window is open.
                let said = trf("The workspace was not renamed: {}", &[&problem]);
                self.sidebar.report(said);
                return cx.notify();
            }
        };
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
