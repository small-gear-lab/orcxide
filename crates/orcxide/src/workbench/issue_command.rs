// The issue command follows Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/lib/workspace/creation/composer-issue-command.ts
//   src/renderer/src/lib/workspace/creation/new-workspace.ts
//   src/renderer/src/components/sidebar/workspace-creation/hook-trust/orca-yaml-trust-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The issue command of a project: what is run beside the agent of a new workspace that was made for an issue.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use orcxide_core::{Hooks, Link, LinkSource};

use super::confirm::{Choice, Confirmation, Line};
use super::{Overlay, Workbench};
use crate::backend::Change;
use crate::i18n::{tr, trf};
use crate::layout::Direction;

/// The issue a workspace that is being made is for.
#[derive(Debug, Clone)]
pub(super) struct Issue {
    path: PathBuf,
    number: String,
    url: String,
}

impl Issue {
    pub(super) fn is_at(&self, path: &Path) -> bool {
        self.path == path
    }
}

/// `template` with the address and the number of the issue put in. None for an address a shell would read as more
/// than one word of text.
fn rendered(template: &str, number: &str, url: &str) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || ":/._~%#+=,@-".contains(c);
    let safe = url.starts_with("http") && url.chars().all(plain) && !url.contains(" #");
    let numbered = !number.is_empty() && number.chars().all(|c| c.is_ascii_digit());
    (safe && numbered).then(|| {
        template
            .trim()
            .replace("{{artifact_url}}", url)
            .replace("{{issue}}", number)
    })
}

impl Workbench {
    /// Remember that the workspace at `path` is made for the issue of `link`, when it is one of GitHub or GitLab.
    pub(super) fn note_issue(&mut self, path: &Path, link: Option<&Link>) {
        if let Some(link) = link.filter(|link| link.source == LinkSource::Issue) {
            self.sidebar.issue = Some(Issue {
                path: path.to_owned(),
                number: link.key.trim_start_matches('#').to_owned(),
                url: link.url.clone(),
            });
        }
    }

    /// Run the issue command of the new workspace of `issue`, asking first about one of `orca.yaml` that was not
    /// accepted.
    pub(super) fn run_issue_command(
        &mut self,
        repository: &Path,
        issue: Issue,
        hooks: &Hooks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(template) = &hooks.issue_command else {
            return;
        };
        let Some(command) = rendered(template, &issue.number, &issue.url) else {
            return;
        };
        if hooks.issue_trusted {
            self.open_issue_command(repository, &issue.path, &command, window, cx);
            return;
        }
        let name = repository.file_name().unwrap_or_default();
        let name = name.to_string_lossy().into_owned();
        let consent = Hooks::issue_consent(template);
        let mut lines = vec![Line::Text(trf(
            "This repository's orca.yaml runs on your machine when this workspace launches with a linked issue. Only run if you trust {}.",
            &[&name],
        ))];
        lines.extend(command.lines().map(|line| Line::Item(line.to_owned())));
        let (repository, path) = (repository.to_owned(), issue.path);
        let run = Choice::new(
            "run-issue-command",
            "Run hooks",
            false,
            move |this, window, cx| {
                let change = Change::Accept {
                    repository: repository.clone(),
                    commands: consent.clone(),
                };
                let (path, command) = (path.clone(), command.clone());
                let repository = repository.clone();
                this.change(change, window, cx, move |this, result, window, cx| {
                    if result.is_ok() {
                        this.open_issue_command(&repository, &path, &command, window, cx);
                    }
                });
            },
        );
        let ticket = self.next_id();
        let title = trf("Run issue command from {}?", &[&name]);
        let asked =
            Confirmation::new(title, lines, vec![run], ticket, cx).cancel_named("Don't run");
        self.ask_confirmation(asked, window, cx);
    }

    /// A pane beside the agent that runs `command`; a tab of its own while a chat covers the terminals.
    fn open_issue_command(
        &mut self,
        repository: &Path,
        path: &Path,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Another workspace was shown meanwhile.
        if self.workspace().path.as_deref() != Some(path) {
            self.show_workspace(Some(path.to_owned()), window, cx);
        }
        let options = self.script_tab(repository, path, "", command);
        if self.overlay == Some(Overlay::Chat) || self.tab().is_none() {
            self.open_tab(options, None, window, cx);
        } else {
            self.split_with(options, Direction::Right, window, cx);
        }
        if let Some(tab) = self.tab_mut() {
            tab.name
                .get_or_insert_with(|| tr("Issue command").to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::rendered;

    #[test]
    fn the_address_and_the_number_are_put_in_and_an_address_with_shell_marks_is_refused() {
        let url = "https://github.com/o/r/issues/12";
        assert_eq!(
            rendered(
                " claude \"Complete {{artifact_url}}\" #{{issue}} ",
                "12",
                url
            )
            .as_deref(),
            Some("claude \"Complete https://github.com/o/r/issues/12\" #12")
        );
        for url in [
            "https://x/$(id)",
            "https://x/1;rm",
            "https://x/a b",
            "https://x/`a`",
            "file:///x",
        ] {
            assert_eq!(rendered("{{artifact_url}}", "1", url), None, "{url}");
        }
        assert_eq!(rendered("{{issue}}", "1;id", url), None);
    }
}
